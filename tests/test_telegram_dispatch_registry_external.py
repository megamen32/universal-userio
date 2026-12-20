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
        import time
        when = int(time.time()) + 86400
        post = call('userio.messages.prepare', {'conversation_id': chat, 'text': 'статья',
                    'request_id': 'telegram-scheduled-fixture-0001'})
        args = dict(draft_id=post['draft_id'], confirm=True, expected_text='статья',
                    expected_chat_id=chat, expected_attachments=[], schedule_date=when)
        class Native:
            def capabilities(self): return ['schedule','media_send']
            def execute(self, req):
                if req['operation']=='media_send':
                    assert len(req['input']['attachments'])==2
                    return dict(version=1,request_id=req['request_id'],ok=True,
                                result=dict(status='sent',peer_ref='fixture-peer',message_ref='78,79'))
                assert req['operation'] == 'schedule'
                events.append(('scheduled', req['input']['schedule_date']))
                return dict(version=1, request_id=req['request_id'], ok=True,
                            result=dict(status='scheduled', peer_ref='fixture-peer', message_ref='77'))
        service.connector_registry.registrations[(store.default_user_id, account)] = [Native()]
        assert not call('userio.messages.schedule', {**args, 'schedule_date': 1})['ok']
        for replay in (False, True):
            res = call('userio.messages.schedule', args)
            assert res['ok'] and res['scheduled'] and not res['sent'] and res['replay'] == replay, res
        assert not call('userio.messages.schedule', {**args, 'schedule_date': when+1})['ok']
        assert events[2:] == [('registry', account, 'schedule'), ('scheduled', when)]
        import hashlib, base64
        files = [dict(filename='photo.jpg', mime_type='image/jpeg', sha256=hashlib.sha256(b).hexdigest(),
                      data_base64=base64.b64encode(b).decode()) for b in (b'first', b'second')]
        album = call('userio.messages.prepare', dict(conversation_id=chat, text='album',
                     request_id='telegram-media-fixture-0001', media=files))
        assert album['ok'] and len(album['expected_attachments']) == 2, album
        assert not call('userio.messages.schedule', {**args, 'draft_id':album['draft_id'], 'expected_text':'album'})['ok']
        immediate = dict(draft_id=album['draft_id'],expected_text='album',expected_attachments=album['expected_attachments'],
                         expected_chat_id=chat,confirm=True)
        assert not call('userio.messages.send',{**immediate,'schedule_date':when})['ok']
        assert call('userio.messages.send',immediate)['sent']
        assert not call('userio.messages.scheduled_edit', dict(conversation_id=chat, message_id=77,
                        expected_version='stale', text='new', confirm=False))['ok']
    finally:
        server.shutdown(); thread.join(); server.server_close(); store.close()
