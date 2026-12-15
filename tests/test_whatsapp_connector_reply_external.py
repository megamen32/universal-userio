"""Approved WhatsApp drafts traverse the public MCP and existing bridge."""
import json
import socket
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from universal_userio.channels.whatsapp import WhatsAppBridgeClient
from universal_userio.contracts import InboxMessage, UserPrincipal
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_approved_reply_uses_registered_bridge_once(tmp_path, monkeypatch):
    events = []
    class Provider(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def do_POST(self):
            events.append((self.path, json.loads(self.rfile.read(int(self.headers['Content-Length'])))))
            self.send_response(200); self.end_headers(); self.wfile.write(b'{"messageId":"fixture"}')
    server = ThreadingHTTPServer(('127.0.0.1', 0), Provider)
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    try:
        store = SQLiteUserIOStore(tmp_path / 'fixture.sqlite')
        owner = store.owner().user_id
        account = 'whatsapp:fixture'
        store.register_account(account_id=account, provider='whatsapp', display_name='fixture', can_read=True, can_reply=True, credential_ref='fixture')
        monkeypatch.setenv('USERIO_CONNECTORS_V1', json.dumps([{'user_id': owner, 'account_ref': account, 'adapter': 'whatsapp-reply'}]))
        bridge = WhatsAppBridgeClient(f'http://127.0.0.1:{server.server_port}', token='')
        service = UserIOService(store, None, None, whatsapp_outbox=bridge)
        assert service.connector_registry.registrations[(owner,account)][0].capabilities() == ['channels.read','reply']
        chat, _ = service.receive(InboxMessage('whatsapp', 'original', 'fixture', 'hello', 1, peer_id='1@s.whatsapp.net'), route_id='whatsapp', account_ref=account)
        surface = UserIOMcpSurface(store, service)
        def call(name, args):
            return json_rpc_response(surface, {'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':name,'arguments':args}})['result']['structuredContent']
        draft = call('userio.messages.prepare', {'conversation_id':chat,'text':'fixture reply','request_id':'fixture-whatsapp-draft-0001'})
        assert draft['ok'], draft
        args = {'draft_id':draft['draft_id'],'confirm':True,'expected_text':'fixture reply','expected_chat_id':chat,'expected_attachments':[]}
        assert not call('userio.messages.send', {**args, 'expected_text':'wrong'})['ok']
        restricted = UserPrincipal(owner, 'fixture', 'user', messenger_accounts=(account,),
            messenger_grants=({'account_ref':account, 'access':'read_only', 'chats':None},))
        assert not UserIOMcpSurface(store, service, restricted).dispatch('userio.messages.send', args)['ok']
        assert not events
        assert call('userio.messages.send', args)['sent']
        assert call('userio.messages.send', args)['sent']
        assert len(events) == 1 and events[0][0] == '/send'
        assert events[0][1]['message'] == 'fixture reply'
        connector=service.connector_registry.registrations[(owner,account)][0]
        request={'version':1,'request_id':'draft:1','operation':'reply','account_ref':account,
                 'input':{'kind':'draft','conversation_id':chat,'peer_ref':'wrong','text':'x','reply_to':None,'attachments':[]}}
        assert connector.execute(request)['error']['code']=='not_found'
        request['input']['peer_ref']='1@s.whatsapp.net'; request['input']['attachments']=[{'name':'x'}]
        assert connector.execute(request)['error']['code']=='unsupported_operation'
        assert len(events)==1
    finally:
        server.shutdown(); thread.join(); server.server_close()


def test_existing_whatsapp_registration_stays_read_only(tmp_path, monkeypatch):
    store=SQLiteUserIOStore(tmp_path/'fixture.sqlite'); owner=store.owner().user_id
    monkeypatch.setenv('USERIO_CONNECTORS_V1',json.dumps([{'user_id':owner,'account_ref':'whatsapp:fixture','adapter':'whatsapp'}]))
    service=UserIOService(store,None,None)
    assert service.connector_registry.registrations[(owner,'whatsapp:fixture')][0].capabilities()==['channels.read']


def test_unknown_send_is_not_replayed(tmp_path, monkeypatch):
    events=[]
    class Provider(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def do_POST(self):
            events.append(self.rfile.read(int(self.headers['Content-Length'])))
            self.connection.shutdown(socket.SHUT_RDWR); self.connection.close()
    server=ThreadingHTTPServer(('127.0.0.1',0),Provider)
    thread=threading.Thread(target=server.serve_forever,daemon=True); thread.start()
    try:
        store=SQLiteUserIOStore(tmp_path/'fixture.sqlite'); owner=store.owner().user_id; account='whatsapp:fixture'
        store.register_account(account_id=account,provider='whatsapp',display_name='fixture',can_read=True,can_reply=True,credential_ref='fixture')
        monkeypatch.setenv('USERIO_CONNECTORS_V1',json.dumps([{'user_id':owner,'account_ref':account,'adapter':'whatsapp-reply'}]))
        service=UserIOService(store,None,None,whatsapp_outbox=WhatsAppBridgeClient(f'http://127.0.0.1:{server.server_port}',token=''))
        chat,_=service.receive(InboxMessage('whatsapp','original','fixture','hello',1,peer_id='1@s.whatsapp.net'),route_id='whatsapp',account_ref=account)
        surface=UserIOMcpSurface(store,service)
        def call(name,args): return json_rpc_response(surface,{'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':name,'arguments':args}})['result']['structuredContent']
        draft=call('userio.messages.prepare',{'conversation_id':chat,'text':'fixture','request_id':'fixture-unknown-0001'})
        args={'draft_id':draft['draft_id'],'confirm':True,'expected_text':'fixture','expected_chat_id':chat,'expected_attachments':[]}
        assert not call('userio.messages.send',args).get('sent')
        assert not call('userio.messages.send',args).get('sent')
        assert len(events)==1
    finally:
        server.shutdown(); thread.join(); server.server_close()
