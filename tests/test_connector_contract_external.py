import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import pytest

from universal_userio.contracts import InboxMessage, UserPrincipal
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_external_connector_real_mcp_read(tmp_path):
    calls = []
    state = {'capabilities': ['channels.read'], 'error': None, 'wrong_id': False}

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_GET(self):
            assert self.headers.get('Authorization') == 'Bearer synthetic-token'
            calls.append('discovery')
            self.reply({'version': 1, 'capabilities': state['capabilities']})

        def do_POST(self):
            assert self.headers.get('Authorization') == 'Bearer synthetic-token'
            request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            calls.append(request)
            if state['error']:
                self.reply({'version': 1, 'request_id': request['request_id'], 'ok': False,
                            'error': {'code': state['error']}})
                return
            self.reply({'version': 1, 'request_id': 'wrong' if state['wrong_id'] else request['request_id'], 'ok': True,
                        'result': {'chat': {'id': request['input']['chat_id'], 'messages': []}}})

        def reply(self, body):
            data = json.dumps(body).encode()
            self.send_response(200)
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        store = SQLiteUserIOStore(tmp_path / 'store.sqlite3')
        service = UserIOService(store, None, None)
        account = 'synthetic-account'
        store.register_account(account_id=account, provider='unseen', display_name='Synthetic',
                               can_read=True, can_reply=False, credential_ref='synthetic')
        chat, _ = service.receive(InboxMessage('unseen', 'message-1', 'Synthetic', 'offline', 1), route_id='unseen')
        store.set_conversation_account(chat, account)
        from universal_userio.connector_contract import HttpConnector, ConnectorRegistry
        service.connector_registry = ConnectorRegistry({(store.owner().user_id, account): [HttpConnector('http://127.0.0.1:%s' % server.server_port, token='synthetic-token')]})
        surface = UserIOMcpSurface(store, service)
        def read(chat_id):
            response = json_rpc_response(surface, {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                'params': {'name': 'userio.channels.read', 'arguments': {'chat_id': chat_id}}})
            return response['result']['structuredContent']
        result = read(chat)
        assert result.get('chat', {}).get('id') == chat, result
        assert calls[-1]['operation'] == 'channels.read'
        assert calls[-1]['account_ref'] == account
        assert 'synthetic-token' not in json.dumps(calls[-1])
        count = len(calls)
        assert not read('not-owned')['ok']
        assert len(calls) == count
        denied = UserPrincipal(store.owner().user_id, 'qa', 'user', messenger_accounts=('another',),
                               messenger_grants=({'account_ref': 'another', 'access': 'read_only', 'chats': None},))
        scoped = UserIOMcpSurface(store, service, denied)
        assert not scoped.dispatch('userio.channels.read', {'channel': 'unseen', 'chat_id': chat})['ok']
        assert len(calls) == count
        allowed = UserPrincipal(store.owner().user_id, 'qa', 'user', messenger_accounts=(account,),
                                messenger_grants=({'account_ref': account, 'access': 'read_only', 'chats': None},))
        assert UserIOMcpSurface(store, service, allowed).dispatch('userio.channels.read',
            {'channel': 'unseen', 'chat_id': chat})['chat']['id'] == chat
        state['capabilities'] = []
        assert read(chat)['error'] == 'unsupported_operation'
        state['capabilities'] = ['channels.read']
        state['error'] = 'not_found'
        assert read(chat)['error'] == 'not_found'
        state['error'] = None
        state['wrong_id'] = True
        assert read(chat)['error'] == 'unknown'
        state['wrong_id'] = False
        with pytest.raises(ValueError, match='token required'):
            HttpConnector('http://127.0.0.1:1234')
        connector = service.connector_registry.registrations[(store.owner().user_id, account)][0]
        service.connector_registry = ConnectorRegistry({(store.owner().user_id, account): [connector, connector]})
        count = len(calls)
        assert read(chat)['error'] == 'invalid_request'
        assert len(calls) == count
        class InProcess:
            def capabilities(self):
                return ['channels.read']

            def execute(self, request):
                return {'version': 1, 'request_id': request['request_id'], 'ok': True,
                        'result': {'chat': {'id': request['input']['chat_id'], 'messages': []}}}

        service.connector_registry = ConnectorRegistry({(store.owner().user_id, account): [InProcess()]})
        assert read(chat)['chat']['id'] == chat
    finally:
        server.shutdown()
        thread.join()
        server.server_close()
