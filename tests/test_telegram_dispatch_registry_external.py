"""Offline HTTP MCP regression for the approved Telegram dispatch boundary."""
import json
import threading
import pytest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.request import Request, urlopen

from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_approved_text_selects_registry_before_fake_outbox(tmp_path):
    events = []
    class FakeOutbox:
        def send_reply(self, **kwargs):
            events.append(('send', kwargs['chat_id'], kwargs['body']))
            return 'fixture-receipt'
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite')
    account = 'telegram:fixture'
    store.register_account(account_id=account, provider='telegram', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='telegram-qr:fixture')
    service = UserIOService(store, None, None, telegram_outbox=FakeOutbox())
    chat, _ = service.receive(InboxMessage('telegram', 'fixture-message', 'fixture-chat', 'hello', 1,
                              peer_id='fixture-peer'), route_id='telegram', account_ref=account)
    surface = UserIOMcpSurface(store, service)
    original = service.connector_registry.execute
    def execute(*args, **kwargs):
        events.append(('registry', args[1], args[2]))
        return original(*args, **kwargs)
    service.connector_registry.execute = execute
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            result = json.dumps(json_rpc_response(surface, body)).encode()
            self.send_response(200); self.end_headers(); self.wfile.write(result)
    server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    def call(name, args):
        data = json.dumps({'jsonrpc': '2.0', 'id': 1, 'method': 'tools/call',
                           'params': {'name': name, 'arguments': args}}).encode()
        with urlopen(Request(f'http://127.0.0.1:{server.server_port}/mcp', data=data,
                             headers={'Content-Type': 'application/json'})) as response:
            return json.load(response)['result']['structuredContent']
    try:
        with pytest.raises(ValueError):
            service.prepare_manual_message(chat, body='reply', request_id='mismatch-anchor-0001',
                reply_to={'message_id': 'fixture-message', 'expected_text': 'wrong'}, notify=False)
        assert not events
        draft = call('userio.messages.prepare', {'conversation_id': chat, 'text': 'reply',
                     'request_id': 'telegram-registry-fixture-0001'})
        assert draft['ok'], draft
        result = call('userio.messages.send', {'draft_id': draft['draft_id'], 'confirm': True,
                      'expected_text': 'reply', 'expected_chat_id': chat, 'expected_attachments': []})
        assert result['sent'], result
        assert events == [('registry', account, 'reply'), ('send', 'fixture-peer', 'reply')]
    finally:
        server.shutdown(); thread.join(); server.server_close(); store.close()
