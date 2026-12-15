"""Approved WhatsApp drafts traverse the public MCP and existing bridge."""
import json
import hashlib
import socket
import os
import subprocess
import time
import urllib.request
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
    assert service.connector_registry.registrations[(owner,'whatsapp:fixture')][0].capabilities()==['channels.read','history']


def test_committed_lost_reply_reconciles_exact_generation(tmp_path, monkeypatch):
    rows={}; sends=[]
    class Provider(BaseHTTPRequestHandler):
        def log_message(self, *_): pass
        def do_POST(self):
            payload=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            sends.append(payload)
            rows[payload['attempt_id']]={'attempt_id':payload['attempt_id'],'account_ref':payload['account_ref'],
                'chat_id':payload['chatId'],'state':'sent','message_id':'3EB0WAORIGINAL12345678',
                'body_sha256':hashlib.sha256(payload['message'].encode()).hexdigest(),'reply_id':''}
            self.connection.shutdown(socket.SHUT_RDWR); self.connection.close()
        def do_GET(self):
            from urllib.parse import urlsplit,parse_qs
            query=parse_qs(urlsplit(self.path).query); row=rows.get(query.get('attempt_id',[''])[0])
            if not row or row['account_ref']!=query.get('account_ref',[''])[0] or row['chat_id']!=query.get('chat_id',[''])[0]:
                self.send_response(404); self.end_headers(); return
            self.send_response(200); self.end_headers(); self.wfile.write(json.dumps(row).encode())
    server=ThreadingHTTPServer(('127.0.0.1',0),Provider)
    thread=threading.Thread(target=server.serve_forever,daemon=True); thread.start()
    try:
        store=SQLiteUserIOStore(tmp_path/'fixture.sqlite'); owner=store.owner().user_id; account='whatsapp:100:account-1'
        store.register_account(account_id=account,provider='whatsapp',display_name='fixture',can_read=True,can_reply=True,credential_ref='whatsapp-qr:account-1')
        monkeypatch.setenv('USERIO_CONNECTORS_V1',json.dumps([{'user_id':owner,'account_ref':account,'adapter':'whatsapp-reply'}]))
        service=UserIOService(store,None,None,whatsapp_outbox=WhatsAppBridgeClient(f'http://127.0.0.1:{server.server_port}',token=''))
        chat,_=service.receive(InboxMessage('whatsapp','original','fixture','hello',1,peer_id='1@s.whatsapp.net'),route_id='whatsapp',account_ref=account)
        surface=UserIOMcpSurface(store,service)
        def call(name,args): return json_rpc_response(surface,{'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':name,'arguments':args}})['result']['structuredContent']
        draft=call('userio.messages.prepare',{'conversation_id':chat,'text':'fixture','request_id':'fixture-reconcile-0001'})
        args={'draft_id':draft['draft_id'],'confirm':True,'expected_text':'fixture','expected_chat_id':chat,'expected_attachments':[]}
        assert not call('userio.messages.send',args).get('sent')
        from universal_userio.connector_contract import ConnectorRegistry
        service.connector_registry=ConnectorRegistry({})
        result=call('userio.draft.reconcile_delivery',args)
        assert result['resolution']=='delivered', result
        assert len(sends)==1
        assert call('userio.messages.send',args)['sent']
        assert len(sends)==1
    finally:
        server.shutdown(); thread.join(); server.server_close()


def test_stale_generation_and_changed_body_never_confirm(tmp_path, monkeypatch):
    from test_whatsapp_delivery_reconciliation import fixture, REF, PEER, ID
    service,draft_id=fixture(tmp_path, status={'attempt_id':'','account_ref':REF,'chat_id':PEER,
                                              'state':'sent','message_id':ID,'body_sha256':'wrong','reply_id':''})
    owner=service._store.default_user_id
    monkeypatch.setenv('USERIO_CONNECTORS_V1',json.dumps([{'user_id':owner,'account_ref':REF,'adapter':'whatsapp-reply'}]))
    from universal_userio.connector_contract import ConnectorRegistry
    service.connector_registry=ConnectorRegistry.from_environment({'whatsapp-reply':lambda *_: object()})
    claim=service._store.draft_delivery_state(draft_id,user_id=owner)
    service._store.pin_whatsapp_connector_attempt(draft_id,user_id=owner,account_ref=REF,peer_id=PEER,generation=claim['generation'],body=service._store.draft(draft_id).body)
    service.whatsapp_outbox.status['attempt_id']=f"{draft_id}:{claim['generation']}"
    draft=service._store.draft(draft_id)
    args={'draft_id':draft_id,'confirm':True,'expected_text':draft.body,'expected_chat_id':draft.conversation_id,'expected_attachments':[]}
    result=UserIOMcpSurface(service._store,service).dispatch('userio.draft.reconcile_delivery',args)
    assert result['resolution']=='unknown' and not result['retry_allowed']


def test_prior_generation_cannot_prove_current_claim(tmp_path, monkeypatch):
    from test_whatsapp_delivery_reconciliation import fixture, REF, PEER, ID
    service,draft_id=fixture(tmp_path, status={'attempt_id':'','account_ref':REF,'chat_id':PEER,
                                              'state':'sent','message_id':ID,'body_sha256':'','reply_id':''})
    owner=service._store.default_user_id
    from universal_userio.connector_contract import ConnectorRegistry
    monkeypatch.setenv('USERIO_CONNECTORS_V1',json.dumps([{'user_id':owner,'account_ref':REF,'adapter':'whatsapp-reply'}]))
    service.connector_registry=ConnectorRegistry.from_environment({'whatsapp-reply':lambda *_: object()})
    claim=service._store.draft_delivery_state(draft_id,user_id=owner)
    service._store.pin_whatsapp_connector_attempt(draft_id,user_id=owner,account_ref=REF,peer_id=PEER,generation=claim['generation'],body=service._store.draft(draft_id).body)
    service.whatsapp_outbox.status.update(attempt_id=f"{draft_id}:{claim['generation']-1}",body_sha256=hashlib.sha256(service._store.draft(draft_id).body.encode()).hexdigest())
    draft=service._store.draft(draft_id)
    args={'draft_id':draft_id,'confirm':True,'expected_text':draft.body,'expected_chat_id':draft.conversation_id,'expected_attachments':[]}
    result=UserIOMcpSurface(service._store,service).dispatch('userio.draft.reconcile_delivery',args)
    assert result.get('resolution')!='delivered'
    assert service._store.draft(draft_id).status=='sending'
    assert not [call for call in service.whatsapp_outbox.calls if call[0]=='send']


def test_legacy_receipt_survives_new_registration(tmp_path, monkeypatch):
    from test_whatsapp_delivery_reconciliation import fixture, REF, PEER, ID
    service,draft_id=fixture(tmp_path,status={'attempt_id':'','account_ref':REF,'chat_id':PEER,'state':'sent','message_id':ID})
    owner=service._store.default_user_id
    service.whatsapp_outbox.status['attempt_id']=draft_id
    from universal_userio.connector_contract import ConnectorRegistry
    monkeypatch.setenv('USERIO_CONNECTORS_V1',json.dumps([{'user_id':owner,'account_ref':REF,'adapter':'whatsapp-reply'}]))
    service.connector_registry=ConnectorRegistry.from_environment({'whatsapp-reply':lambda *_: object()})
    draft=service._store.draft(draft_id)
    args={'draft_id':draft_id,'confirm':True,'expected_text':draft.body,'expected_chat_id':draft.conversation_id,'expected_attachments':[]}
    assert UserIOMcpSurface(service._store,service).dispatch('userio.draft.reconcile_delivery',args)['resolution']=='delivered'
    assert not [call for call in service.whatsapp_outbox.calls if call[0]=='send']


def test_public_mcp_through_packaged_bridge_after_lost_response(tmp_path, monkeypatch):
    from pathlib import Path
    from urllib.parse import urlsplit
    bridge_dir=Path(__file__).resolve().parents[1]/'deploy/whatsapp-qr-connector'
    accounts=[]
    class Core(BaseHTTPRequestHandler):
        def log_message(self,*_): pass
        def do_GET(self):
            self.send_response(200); self.end_headers(); self.wfile.write(b'{"user_id":"user_owner","can_manage":true}')
        def do_POST(self):
            body=json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            if self.path=='/v1/accounts': accounts.append(body)
            self.send_response(202); self.end_headers(); self.wfile.write(b'{}')
    core=ThreadingHTTPServer(('127.0.0.1',0),Core)
    core_thread=threading.Thread(target=core.serve_forever,daemon=True); core_thread.start()
    reserve=socket.socket(); reserve.bind(('127.0.0.1',0)); port=reserve.getsockname()[1]; reserve.close()
    env=dict(os.environ,PORT=str(port),PUBLIC_PREFIX='',USERIO_WHATSAPP_STATE_DIR=str(tmp_path/'wa'),
             UNIVERSAL_USERIO_URL=f'http://127.0.0.1:{core.server_port}',USERIO_API_TOKEN='fixture-service')
    child=subprocess.Popen(['node','--experimental-loader='+str(bridge_dir/'fixtures/mock-loader.mjs'),str(bridge_dir/'server.mjs')],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    class Forward(BaseHTTPRequestHandler):
        def log_message(self,*_): pass
        def do_POST(self):
            payload=self.rfile.read(int(self.headers['Content-Length']))
            req=urllib.request.Request(f'http://127.0.0.1:{port}'+self.path,data=payload,headers={'Authorization':'Bearer fixture-service','Content-Type':'application/json'})
            with urllib.request.urlopen(req,timeout=5) as response: assert response.status==200; response.read()
            sends.append(json.loads(payload)); self.connection.shutdown(socket.SHUT_RDWR); self.connection.close()
        def do_GET(self):
            req=urllib.request.Request(f'http://127.0.0.1:{port}'+self.path,headers={'Authorization':'Bearer fixture-service'})
            try:
                with urllib.request.urlopen(req,timeout=5) as response: data=response.read(); status=response.status
            except urllib.error.HTTPError as error: data=error.read(); status=error.code
            self.send_response(status); self.end_headers(); self.wfile.write(data)
    sends=[]; proxy=ThreadingHTTPServer(('127.0.0.1',0),Forward)
    proxy_thread=threading.Thread(target=proxy.serve_forever,daemon=True); proxy_thread.start()
    try:
        deadline=time.monotonic()+10
        while True:
            try:
                request=urllib.request.Request(f'http://127.0.0.1:{port}/new',headers={'Cookie':'userio_web_session=fixture'})
                urllib.request.urlopen(request,timeout=1).read(); break
            except Exception:
                if time.monotonic()>deadline: raise
                time.sleep(.05)
        while not accounts:
            if time.monotonic()>deadline: raise AssertionError('mock account not registered')
            time.sleep(.05)
        store=SQLiteUserIOStore(tmp_path/'fixture.sqlite'); owner=store.owner().user_id
        account=accounts[0]['id']
        assert owner=='user_owner'
        store.register_account(account_id=account,provider='whatsapp',display_name='fixture',can_read=True,can_reply=True,credential_ref='whatsapp-qr:account-1')
        monkeypatch.setenv('USERIO_CONNECTORS_V1',json.dumps([{'user_id':owner,'account_ref':account,'adapter':'whatsapp-reply'}]))
        service=UserIOService(store,None,None,whatsapp_outbox=WhatsAppBridgeClient(f'http://127.0.0.1:{proxy.server_port}',token='fixture-service'))
        chat,_=service.receive(InboxMessage('whatsapp','original','fixture','hello',1,peer_id='peer@s.whatsapp.net'),route_id='whatsapp',account_ref=account)
        surface=UserIOMcpSurface(store,service)
        def call(name,args): return json_rpc_response(surface,{'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':name,'arguments':args}})['result']['structuredContent']
        draft=call('userio.messages.prepare',{'conversation_id':chat,'text':'fixture','request_id':'fixture-packaged-0001'})
        args={'draft_id':draft['draft_id'],'confirm':True,'expected_text':'fixture','expected_chat_id':chat,'expected_attachments':[]}
        assert not call('userio.messages.send',args).get('sent')
        assert len(sends)==1
        result=call('userio.draft.reconcile_delivery',args)
        assert result['resolution']=='delivered',result
        assert call('userio.messages.send',args)['sent']
        assert len(sends)==1
    finally:
        proxy.shutdown(); proxy_thread.join(); proxy.server_close()
        child.terminate(); child.wait(timeout=5)
        core.shutdown(); core_thread.join(); core.server_close()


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
