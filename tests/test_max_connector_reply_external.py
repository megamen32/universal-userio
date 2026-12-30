"""MAX approved draft delivery through a disposable local bridge."""
import json
import threading
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_max_approved_draft_uses_connector_once(tmp_path, monkeypatch):
    events = []
    class Bridge(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def do_POST(self):
            events.append(json.loads(self.rfile.read(int(self.headers['Content-Length']))))
            self.send_response(200); self.end_headers(); self.wfile.write(b'{"message_id":"fixture-receipt"}')
    server = ThreadingHTTPServer(('127.0.0.1', 0), Bridge)
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    class Client:
        def send(self, *, chat_id, text, cid):
            request = urllib.request.Request(f'http://127.0.0.1:{server.server_port}/send',
                data=json.dumps({'chat_id':chat_id, 'text':text, 'cid':cid}).encode())
            with urllib.request.urlopen(request) as response: return json.load(response)
    try:
        store = SQLiteUserIOStore(tmp_path/'fixture.sqlite'); owner = store.owner().user_id
        store.register_account(account_id='max', provider='max', display_name='fixture',
                               can_read=True, can_reply=True, credential_ref='fixture', enabled=True)
        monkeypatch.delenv('USERIO_CONNECTORS_V1', raising=False)
        service = UserIOService(store, None, None, max_client=Client(), max_user_id=owner, max_manual_approve=True)
        chat, _ = service.receive(InboxMessage('max','original','fixture','hello',1,peer_id='-5'), route_id='max', account_ref='max')
        surface = UserIOMcpSurface(store, service)
        draft = surface.dispatch('userio.messages.prepare', {'conversation_id':chat,'text':'reply','request_id':'max-fixture-draft-0001'})
        assert draft['ok'] and not events
        args = {'draft_id':draft['draft_id'],'confirm':True,'expected_text':'reply','expected_chat_id':chat,'expected_attachments':[]}
        connector = service.account_binding_tables['reply']['max'](owner, 'max')
        request = {'version':1, 'request_id':draft['draft_id']+':1', 'operation':'reply', 'account_ref':'max',
                   'input':{'kind':'draft','conversation_id':chat,'peer_ref':'wrong','text':'reply','reply_to':None,'attachments':[]}}
        assert connector.execute(request)['error']['code'] == 'not_found'
        request['account_ref'] = 'wrong'
        assert connector.execute(request)['error']['code'] == 'invalid_request'
        assert not events
        assert surface.dispatch('userio.messages.send', args)['sent']
        assert surface.dispatch('userio.messages.send', args)['sent']
        assert len(events) == 1 and events[0]['chat_id'] == '-5'
    finally:
        server.shutdown(); thread.join(); server.server_close()


def test_unknown_reply_is_not_replayed(tmp_path, monkeypatch):
    calls = []
    class Client:
        def send(self, **kwargs):
            calls.append(kwargs)
            raise TimeoutError('response lost')
    store = SQLiteUserIOStore(tmp_path/'unknown.sqlite'); owner = store.owner().user_id
    store.register_account(account_id='max', provider='max', display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='fixture', enabled=True)
    monkeypatch.setenv('USERIO_CONNECTORS_V1', json.dumps([{'user_id':owner,'account_ref':'max','adapter':'max-reply'}]))
    service = UserIOService(store, None, None, max_client=Client(), max_user_id=owner, max_manual_approve=True)
    chat, _ = service.receive(InboxMessage('max','original','fixture','hello',1,peer_id='-5'), route_id='max', account_ref='max')
    surface = UserIOMcpSurface(store, service)
    draft = surface.dispatch('userio.messages.prepare', {'conversation_id':chat,'text':'reply','request_id':'max-fixture-draft-0002'})
    args = {'draft_id':draft['draft_id'],'confirm':True,'expected_text':'reply','expected_chat_id':chat,'expected_attachments':[]}
    try:
        surface.dispatch('userio.messages.send', args)
    except Exception:
        pass
    try:
        surface.dispatch('userio.messages.send', args)
    except Exception:
        pass
    assert len(calls) == 1
