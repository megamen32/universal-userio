"""Exercise the MCP approval and background retry against an isolated HTTP connector."""
import json
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from universal_userio.connector_contract import ConnectorRegistry, HttpConnector
from universal_userio.contracts import InboxMessage
from universal_userio.delivery_reconciliation import TelegramDeliveryReconciliationWorker
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_retry_through_mcp_and_http(tmp_path):
    calls = []
    account = 'telegram:123'
    peer = '456'

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def respond(self, value):
            self.send_response(200)
            self.end_headers()
            self.wfile.write(json.dumps(value).encode())

        def do_GET(self):
            self.respond({'version': 1, 'capabilities': ['reply', 'channels.read']})

        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            calls.append(request)
            if len(calls) == 1:
                self.close_connection = True
                return
            if request['operation'] == 'channels.read':
                result = {'chat': {'peer_id': peer, 'messages': []}}
            else:
                result = {'status': 'sent', 'peer_ref': peer, 'message_ref': 'synthetic:502'}
            self.respond({'version': 1, 'request_id': request['request_id'], 'ok': True, 'result': result})

    with ThreadingHTTPServer(('127.0.0.1', 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            store = SQLiteUserIOStore(tmp_path / 'isolated.sqlite3')
            user = store.default_user_id
            store.register_account(account_id=account, provider='telegram', display_name='QA',
                                   can_read=True, can_reply=True, credential_ref='qa', user_id=user)
            service = UserIOService(store, None, None, telegram_outbox=object())
            connector = HttpConnector(f'http://127.0.0.1:{server.server_port}', token='qa')
            service.connector_registry = ConnectorRegistry({(user, account): [connector]})
            chat, _ = service.receive(InboxMessage('telegram', f'{account}|{peer}:1', 'QA', 'hi', 1,
                                      peer_id=peer), route_id='telegram', account_ref=account, user_id=user)
            mcp = UserIOMcpSurface(store, service)
            preview = mcp.dispatch('userio.messages.prepare', {'conversation_id': chat,
                                   'text': 'reply', 'request_id': 'synthetic-automatic-retry'})
            draft = preview['draft_id']
            args = {'draft_id': draft, 'confirm': True, 'expected_text': 'reply',
                    'expected_chat_id': chat, 'expected_attachments': []}
            assert not mcp.dispatch('userio.messages.send', args)['ok']
            check = mcp.dispatch('userio.draft.reconcile_delivery', {**args, 'provider_history': True})
            assert check['ok'] and not check['retry_allowed']
            assert store.draft(draft).status == 'sending'
            with store._connection:
                store._connection.execute('UPDATE drafts SET sending_at=?,delivery_next_check_at=0 WHERE id=?',
                                          (time.time()-180, draft))
            worker = TelegramDeliveryReconciliationWorker(service)
            assert worker.run_once() == 1
            assert store.draft(draft).receipt == 'synthetic:502'
            assert worker.run_once() == 0
            assert mcp.dispatch('userio.messages.send', args)['sent']
            assert [x['operation'] for x in calls] == ['reply', 'channels.read', 'channels.read', 'reply']
            assert calls[0]['input'] == calls[-1]['input']
            assert [calls[i]['request_id'] for i in (0, -1)] == [f'{draft}:1', f'{draft}:2']
        finally:
            server.shutdown()
            thread.join()
