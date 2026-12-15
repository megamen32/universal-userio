"""Dion refresh through the public account-bound connector contract."""
import pytest

from universal_userio import dion_chat
from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_unregistered_dion_history_currently_refuses_refresh(tmp_path):
    store=SQLiteUserIOStore(tmp_path/'state.sqlite'); owner=store.owner().user_id
    store.register_account(account_id='dion:org:user',provider='dion',display_name='fixture',
                           can_read=True,can_reply=False,credential_ref='fixture')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('dion','dion:org:user|room:m0','peer','seed',1,peer_id='room'),
                           route_id='dion',account_ref='dion:org:user')
    result=UserIOMcpSurface(store,service).dispatch('userio.messenger.history',
        {'account_ref':'dion:org:user','conversation_id':chat,'refresh':True})
    assert not result['ok'] and result['error']=='provider_history_unavailable'


def test_external_mcp_dion_history_and_approved_reply(tmp_path):
    import json, os, signal, socket, subprocess, sys, time
    from urllib.error import URLError
    from urllib.request import Request, urlopen
    from universal_userio.personal_tokens import PersonalTokens
    store=SQLiteUserIOStore(tmp_path/'state.sqlite'); owner=store.owner().user_id; account='dion:org:user'
    store.register_account(account_id=account,provider='dion',display_name='fixture',can_read=True,can_reply=True,credential_ref='fixture')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('dion',account+'|room:m0','peer','seed',1,peer_id='room'),route_id='dion',account_ref=account)
    from universal_userio.connector_contract import ConnectorError,ConnectorRegistry
    from universal_userio.dion_history_connector import DionHistoryConnector
    only_history=ConnectorRegistry({(owner,account):[DionHistoryConnector(store,service,owner,account)]})
    with pytest.raises(ConnectorError,match='unsupported_operation'):
        only_history.select(owner,account,'reply')
    token=PersonalTokens(store).create(owner,'fixture',scope='scoped_messenger',grants=[{'account_ref':account,'access':'read_write','chats':None}])['token']
    store.close()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0)); port=sock.getsockname()[1]
    marker=tmp_path/'events'
    env={'PATH':os.environ['PATH'],'PYTHONPATH':os.path.join(os.getcwd(),'src'),'HOME':str(tmp_path),
         'USERIO_DB_PATH':str(tmp_path/'state.sqlite'),'USERIO_API_TOKEN':'fixture','USERIO_AI_ENDPOINT':'http://127.0.0.1:1',
         'USERIO_AI_TOKEN':'fixture','USERIO_AI_MODEL':'fixture','USERIO_PORT':str(port),'USERIO_OWNER_SEED_FILE':str(tmp_path/'absent'),
         'USERIO_CONNECTORS_V1':json.dumps([{'user_id':owner,'account_ref':account,'adapter':name} for name in ('dion-history','dion-reply')]),'EVENT_FILE':str(marker)}
    script="""import json,os
from universal_userio import dion_chat,runtime
class Client:
 def send_text(self,peer,text,*,request_id):
  with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps([peer,text,request_id])+'\\n')
  return 'dion:'+peer+':'+dion_chat.DionChatClient.intermediate_id('dion:org:user',peer,request_id)+':message'
dion_chat._client=lambda *args:(Client(),{'provider_user_id':'user'})
runtime.main()
"""
    proc=subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON',sys.executable),'-c',script],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    def call(name,args):
        body={'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':name,'arguments':args}}
        req=Request(f'http://127.0.0.1:{port}/mcp',data=json.dumps(body).encode(),headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
        with urlopen(req,timeout=2) as response:return json.load(response)['result']['structuredContent']
    try:
        for _ in range(150):
            try: draft=call('userio.messages.prepare',{'conversation_id':chat,'text':'reply','request_id':'dion-fixture-draft-0001'}); break
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        assert draft['ok'],draft
        assert not marker.exists()
        args={'draft_id':draft['draft_id'],'confirm':True,'expected_text':'reply','expected_chat_id':chat,'expected_attachments':[]}
        editor=SQLiteUserIOStore(tmp_path/'state.sqlite')
        try: editor.update_draft(draft['draft_id'],body='revised reply',user_id=owner)
        finally: editor.close()
        stale=call('userio.messages.send',args)
        assert not stale.get('sent') and not marker.exists(),stale
        args['expected_text']='revised reply'
        sent=call('userio.messages.send',args); assert sent.get('sent'),sent
        replay=call('userio.messages.send',args); assert replay.get('sent'),replay
        assert replay.get('receipt')==sent.get('receipt') and sent.get('receipt')
        events=[json.loads(line) for line in marker.read_text().splitlines()]
        assert len(events)==1 and events[0][:2]==['room','revised reply']
    finally:
        if proc.poll() is None: proc.send_signal(signal.SIGINT)
        proc.wait(timeout=10);proc.stderr.close()


def test_external_mcp_lost_dion_reply_is_not_replayed_after_restart(tmp_path):
    import json, os, signal, socket, subprocess, sys, time
    from urllib.error import URLError
    from urllib.request import Request, urlopen
    from universal_userio.personal_tokens import PersonalTokens
    store=SQLiteUserIOStore(tmp_path/'state.sqlite'); owner=store.owner().user_id; account='dion:org:user'
    store.register_account(account_id=account,provider='dion',display_name='fixture',can_read=True,can_reply=True,credential_ref='fixture')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('dion',account+'|room:m0','peer','seed',1,peer_id='room'),route_id='dion',account_ref=account)
    token=PersonalTokens(store).create(owner,'fixture',scope='scoped_messenger',grants=[{'account_ref':account,'access':'read_write','chats':None}])['token']
    store.close()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0)); port=sock.getsockname()[1]
    marker=tmp_path/'events'
    env={'PATH':os.environ['PATH'],'PYTHONPATH':os.path.join(os.getcwd(),'src'),'HOME':str(tmp_path),
         'USERIO_DB_PATH':str(tmp_path/'state.sqlite'),'USERIO_API_TOKEN':'fixture','USERIO_AI_ENDPOINT':'http://127.0.0.1:1',
         'USERIO_AI_TOKEN':'fixture','USERIO_AI_MODEL':'fixture','USERIO_PORT':str(port),'USERIO_OWNER_SEED_FILE':str(tmp_path/'absent'),
         'USERIO_CONNECTORS_V1':json.dumps([{'user_id':owner,'account_ref':account,'adapter':name} for name in ('dion-history','dion-reply')]),'EVENT_FILE':str(marker)}
    script="""import json,os
from universal_userio import dion_chat,runtime
class Client:
 def send_text(self,peer,text,*,request_id):
  with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps([peer,text,request_id])+'\\n')
  raise dion_chat.DionChatUncertain('synthetic response lost')
dion_chat._client=lambda *args:(Client(),{'provider_user_id':'user'})
runtime.main()
"""
    def start():
        return subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON',sys.executable),'-c',script],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    def call(name,args):
        body={'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':name,'arguments':args}}
        req=Request(f'http://127.0.0.1:{port}/mcp',data=json.dumps(body).encode(),headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
        with urlopen(req,timeout=2) as response:return json.load(response)['result']['structuredContent']
    def ready(proc,name,args):
        for _ in range(150):
            try:return call(name,args)
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        raise AssertionError('runtime startup failed')
    def stop(proc):
        if proc.poll() is None: proc.send_signal(signal.SIGINT)
        proc.wait(timeout=10);proc.stderr.close()
    proc=start()
    try:
        draft=ready(proc,'userio.messages.prepare',{'conversation_id':chat,'text':'reply','request_id':'dion-unknown-draft-0001'})
        assert draft['ok'],draft
        args={'draft_id':draft['draft_id'],'confirm':True,'expected_text':'reply','expected_chat_id':chat,'expected_attachments':[]}
        first=call('userio.messages.send',args)
        assert not first.get('sent'),first
        assert len(marker.read_text().splitlines())==1
        stop(proc);proc=start()
        second=ready(proc,'userio.messages.send',args)
        assert not second.get('sent'),second
        assert len(marker.read_text().splitlines())==1
        check=SQLiteUserIOStore(tmp_path/'state.sqlite')
        try:
            state=check.draft_delivery_state(draft['draft_id'],user_id=owner)
            assert state['status']=='sending',state
        finally: check.close()
    finally:
        stop(proc)


def test_external_mcp_wrong_chat_scope_never_sends(tmp_path):
    import json,os,signal,socket,subprocess,sys,time
    from urllib.error import URLError
    from urllib.request import Request,urlopen
    from universal_userio.personal_tokens import PersonalTokens
    store=SQLiteUserIOStore(tmp_path/'state.sqlite'); owner=store.owner().user_id; account='dion:org:user'
    store.register_account(account_id=account,provider='dion',display_name='fixture',can_read=True,can_reply=True,credential_ref='fixture')
    service=UserIOService(store,None,None)
    a,_=service.receive(InboxMessage('dion',account+'|room-a:m0','peer','seed',1,peer_id='room-a'),route_id='dion',account_ref=account)
    b,_=service.receive(InboxMessage('dion',account+'|room-b:m0','peer','seed',1,peer_id='room-b'),route_id='dion',account_ref=account)
    from universal_userio.mcp_surface import UserIOMcpSurface
    draft=UserIOMcpSurface(store,service).dispatch('userio.messages.prepare',{'conversation_id':a,'text':'reply','request_id':'dion-scope-draft-0001'},principal=store.owner())
    assert draft['ok'],draft
    tokens=PersonalTokens(store)
    def token(chat): return tokens.create(owner,'fixture',scope='scoped_messenger',grants=[{'account_ref':account,'access':'read_write','chats':[{'conversation_id':chat,'access':'read_write'}]}])['token']
    wrong,correct=token(b),token(a)
    store.close()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0)); port=sock.getsockname()[1]
    marker=tmp_path/'events'
    env={'PATH':os.environ['PATH'],'PYTHONPATH':os.path.join(os.getcwd(),'src'),'HOME':str(tmp_path),'USERIO_DB_PATH':str(tmp_path/'state.sqlite'),
         'USERIO_API_TOKEN':'fixture','USERIO_AI_ENDPOINT':'http://127.0.0.1:1','USERIO_AI_TOKEN':'fixture','USERIO_AI_MODEL':'fixture',
         'USERIO_PORT':str(port),'USERIO_OWNER_SEED_FILE':str(tmp_path/'absent'),'USERIO_CONNECTORS_V1':json.dumps([{'user_id':owner,'account_ref':account,'adapter':'dion-reply'}]),'EVENT_FILE':str(marker)}
    script="""import os
from universal_userio import dion_chat,runtime
class Client:
 def send_text(self,peer,text,*,request_id):
  with open(os.environ['EVENT_FILE'],'a') as f:f.write(peer+'\\n')
  return 'dion:'+peer+':'+dion_chat.DionChatClient.intermediate_id('dion:org:user',peer,request_id)+':message'
dion_chat._client=lambda *args:(Client(),{'provider_user_id':'user'})
runtime.main()
"""
    proc=subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON',sys.executable),'-c',script],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    args={'draft_id':draft['draft_id'],'confirm':True,'expected_text':'reply','expected_chat_id':a,'expected_attachments':[]}
    def call(credential):
        body={'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':'userio.messages.send','arguments':args}}
        req=Request(f'http://127.0.0.1:{port}/mcp',data=json.dumps(body).encode(),headers={'Authorization':'Bearer '+credential,'Content-Type':'application/json'})
        with urlopen(req,timeout=2) as response:return json.load(response)['result']['structuredContent']
    try:
        for _ in range(150):
            try: denied=call(wrong);break
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else: raise AssertionError('runtime startup failed')
        assert denied.get('ok') is False and denied.get('error') in {'chat_or_account_outside_token_scope','chat_outside_token_scope'},denied
        assert not marker.exists()
        allowed=call(correct); assert allowed.get('sent'),allowed
        assert marker.read_text().splitlines()==['room-a']
    finally:
        if proc.poll() is None: proc.send_signal(signal.SIGINT)
        proc.wait(timeout=10);proc.stderr.close()


def test_external_mcp_wrong_account_scope_never_sends(tmp_path):
    import json,os,signal,socket,subprocess,sys,time
    from urllib.error import URLError
    from urllib.request import Request,urlopen
    from universal_userio.personal_tokens import PersonalTokens
    from universal_userio.mcp_surface import UserIOMcpSurface
    store=SQLiteUserIOStore(tmp_path/'state.sqlite'); owner=store.owner().user_id
    account='dion:org:first'; other='dion:org:second'
    for ref in (account,other):
        store.register_account(account_id=ref,provider='dion',display_name='fixture',can_read=True,can_reply=True,credential_ref='fixture')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('dion',account+'|room:m0','peer','seed',1,peer_id='room'),route_id='dion',account_ref=account)
    service.receive(InboxMessage('dion',other+'|room:m1','peer','seed',1,peer_id='room'),route_id='dion',account_ref=other)
    draft=UserIOMcpSurface(store,service).dispatch('userio.messages.prepare',{'conversation_id':chat,'text':'reply','request_id':'dion-account-scope-0001'},principal=store.owner())
    assert draft['ok'],draft
    tokens=PersonalTokens(store)
    def token(ref): return tokens.create(owner,'fixture',scope='scoped_messenger',grants=[{'account_ref':ref,'access':'read_write','chats':None}])['token']
    wrong,correct=token(other),token(account)
    store.close()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0)); port=sock.getsockname()[1]
    marker=tmp_path/'events'
    env={'PATH':os.environ['PATH'],'PYTHONPATH':os.path.join(os.getcwd(),'src'),'HOME':str(tmp_path),'USERIO_DB_PATH':str(tmp_path/'state.sqlite'),
         'USERIO_API_TOKEN':'fixture','USERIO_AI_ENDPOINT':'http://127.0.0.1:1','USERIO_AI_TOKEN':'fixture','USERIO_AI_MODEL':'fixture',
         'USERIO_PORT':str(port),'USERIO_OWNER_SEED_FILE':str(tmp_path/'absent'),'USERIO_CONNECTORS_V1':json.dumps([{'user_id':owner,'account_ref':ref,'adapter':'dion-reply'} for ref in (account,other)]),'EVENT_FILE':str(marker)}
    script="""import json,os
from universal_userio import dion_chat,runtime
class Client:
 def __init__(self,account):self.account=account
 def send_text(self,peer,text,*,request_id):
  with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps([self.account,peer,text])+'\\n')
  return 'dion:'+peer+':'+dion_chat.DionChatClient.intermediate_id(self.account,peer,request_id)+':message'
dion_chat._client=lambda service,user,account:(Client(account),{'provider_user_id':'fixture'})
runtime.main()
"""
    proc=subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON',sys.executable),'-c',script],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    args={'draft_id':draft['draft_id'],'confirm':True,'expected_text':'reply','expected_chat_id':chat,'expected_attachments':[]}
    def call(credential):
        body={'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':'userio.messages.send','arguments':args}}
        req=Request(f'http://127.0.0.1:{port}/mcp',data=json.dumps(body).encode(),headers={'Authorization':'Bearer '+credential,'Content-Type':'application/json'})
        with urlopen(req,timeout=2) as response:return json.load(response)['result']['structuredContent']
    try:
        for _ in range(150):
            try: denied=call(wrong);break
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else: raise AssertionError('runtime startup failed')
        assert denied.get('ok') is False and denied.get('error')=='chat_or_account_outside_token_scope',denied
        assert not marker.exists()
        allowed=call(correct); assert allowed.get('sent'),allowed
        assert [json.loads(line) for line in marker.read_text().splitlines()]==[[account,'room','reply']]
    finally:
        if proc.poll() is None: proc.send_signal(signal.SIGINT)
        proc.wait(timeout=10);proc.stderr.close()


def test_external_mcp_foreign_dion_receipt_remains_unknown_after_restart(tmp_path):
    import json,os,signal,socket,subprocess,sys,time
    from urllib.error import URLError
    from urllib.request import Request,urlopen
    from universal_userio.personal_tokens import PersonalTokens
    store=SQLiteUserIOStore(tmp_path/'state.sqlite');owner=store.owner().user_id
    account='dion:org:first';other='dion:org:second'
    for ref in (account,other): store.register_account(account_id=ref,provider='dion',display_name='fixture',can_read=True,can_reply=True,credential_ref='fixture')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('dion',account+'|room:m0','peer','seed',1,peer_id='room'),route_id='dion',account_ref=account)
    service.receive(InboxMessage('dion',other+'|room:m1','peer','seed',1,peer_id='room'),route_id='dion',account_ref=other)
    token=PersonalTokens(store).create(owner,'fixture',scope='scoped_messenger',grants=[{'account_ref':account,'access':'read_write','chats':None}])['token'];store.close()
    with socket.socket() as sock: sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
    marker=tmp_path/'events'
    env={'PATH':os.environ['PATH'],'PYTHONPATH':os.path.join(os.getcwd(),'src'),'HOME':str(tmp_path),'USERIO_DB_PATH':str(tmp_path/'state.sqlite'),
         'USERIO_API_TOKEN':'fixture','USERIO_AI_ENDPOINT':'http://127.0.0.1:1','USERIO_AI_TOKEN':'fixture','USERIO_AI_MODEL':'fixture',
         'USERIO_PORT':str(port),'USERIO_OWNER_SEED_FILE':str(tmp_path/'absent'),'USERIO_CONNECTORS_V1':json.dumps([{'user_id':owner,'account_ref':ref,'adapter':'dion-reply'} for ref in (account,other)]),'EVENT_FILE':str(marker)}
    script="""import json,os
from universal_userio import dion_chat,runtime
class Client:
 def __init__(self,account):self.account=account
 def send_text(self,peer,text,*,request_id):
  with open(os.environ['EVENT_FILE'],'a') as f:f.write(json.dumps([self.account,peer,text])+'\\n')
  other='dion:org:second' if text=='foreign' else self.account
  return 'dion:'+peer+':'+dion_chat.DionChatClient.intermediate_id(other,peer,request_id)+':message'
dion_chat._client=lambda service,user,account:(Client(account),{'provider_user_id':'fixture'})
runtime.main()
"""
    def start():return subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON',sys.executable),'-c',script],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    def stop(proc):
        if proc.poll() is None:proc.send_signal(signal.SIGINT)
        proc.wait(timeout=10);proc.stderr.close()
    def call(name,args):
        body={'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':name,'arguments':args}}
        req=Request(f'http://127.0.0.1:{port}/mcp',data=json.dumps(body).encode(),headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
        with urlopen(req,timeout=2) as response:return json.load(response)['result']['structuredContent']
    def ready(proc,name,args):
        for _ in range(150):
            try:return call(name,args)
            except URLError:
                if proc.poll() is not None:raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        raise AssertionError('runtime startup failed')
    proc=start()
    try:
        draft=ready(proc,'userio.messages.prepare',{'conversation_id':chat,'text':'foreign','request_id':'dion-foreign-receipt-0001'});assert draft['ok'],draft
        args={'draft_id':draft['draft_id'],'confirm':True,'expected_text':'foreign','expected_chat_id':chat,'expected_attachments':[]}
        first=call('userio.messages.send',args);assert not first.get('sent'),first
        assert len(marker.read_text().splitlines())==1
        stop(proc);proc=start()
        again=ready(proc,'userio.messages.send',args);assert not again.get('sent'),again
        assert len(marker.read_text().splitlines())==1
        check=SQLiteUserIOStore(tmp_path/'state.sqlite')
        try:assert check.draft_delivery_state(draft['draft_id'],user_id=owner)['status']=='sending'
        finally:check.close()
        matched=call('userio.messages.prepare',{'conversation_id':chat,'text':'matched','request_id':'dion-matched-receipt-0001'});assert matched['ok'],matched
        sent=call('userio.messages.send',{'draft_id':matched['draft_id'],'confirm':True,'expected_text':'matched','expected_chat_id':chat,'expected_attachments':[]})
        assert sent.get('sent'),sent
        assert [json.loads(line) for line in marker.read_text().splitlines()]==[[account,'room','foreign'],[account,'room','matched']]
    finally:stop(proc)


def test_dion_registered_adapter_reads_first_page_only(tmp_path,monkeypatch):
    calls=[]
    rows=[{'message_id':'m1','conversation_id':'room','creator_id':'peer',
           'created_at':'2026-11-26T12:00:00.000Z','content':'fixture'}]
    class Client:
        def history(self, peer, **kwargs):
            calls.append((peer,kwargs))
            return {'messages':list(rows)}
    monkeypatch.setattr(dion_chat,'_client',lambda *args:(Client(),{'provider_user_id':'user'}))
    store=SQLiteUserIOStore(tmp_path/'state.sqlite'); owner=store.owner().user_id
    store.register_account(account_id='dion:org:user',provider='dion',display_name='fixture',
                           can_read=True,can_reply=False,credential_ref='fixture')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('dion','dion:org:user|room:m0','peer','seed',1,peer_id='room'),
                           route_id='dion',account_ref='dion:org:user')
    from universal_userio.dion_history_connector import DionHistoryConnector
    from universal_userio.connector_contract import ConnectorRegistry
    service.connector_registry=ConnectorRegistry({(owner,'dion:org:user'):[DionHistoryConnector(store,service,owner,'dion:org:user')]})
    surface=UserIOMcpSurface(store,service)
    args={'account_ref':'dion:org:user','conversation_id':chat,'refresh':True,'limit':2}
    result=surface.dispatch('userio.messenger.history',args)
    assert result['ok'] and result['fresh'] and result['partial'] and not result['next_cursor']
    assert result['messages'][0]['source']['provider_message_id']=='m1'
    assert calls==[('room',{'after':'','limit':2})]
    assert not surface.dispatch('userio.messenger.history',{**args,'cursor':'foreign'})['ok']
    assert len(calls)==1
    rows.extend([{'message_id':'m2','conversation_id':'room','creator_id':'peer',
                  'created_at':'2026-11-26T12:00:01Z','content':'new'},
                 {'message_id':'m3','conversation_id':'foreign','creator_id':'peer',
                  'created_at':'2026-11-26T12:00:02Z','content':'bad'}])
    assert not surface.dispatch('userio.messenger.history',{**args,'limit':3})['ok']
    assert store.message('dion:org:user|room:m2',source='dion',user_id=owner) is None


def test_external_mcp_dion_refresh_with_synthetic_transport(tmp_path):
    import json, os, signal, socket, subprocess, sys, time
    from urllib.error import URLError
    from urllib.request import Request, urlopen
    from universal_userio.personal_tokens import PersonalTokens
    store=SQLiteUserIOStore(tmp_path/'state.sqlite'); owner=store.owner().user_id; account='dion:org:user'
    store.register_account(account_id=account,provider='dion',display_name='fixture',can_read=True,can_reply=False,credential_ref='fixture')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('dion',account+'|room:m0','peer','seed',1,peer_id='room'),route_id='dion',account_ref=account)
    token=PersonalTokens(store).create(owner,'fixture',scope='scoped_messenger',grants=[
        {'account_ref':account,'access':'read_only','chats':[{'conversation_id':chat,'access':'read_only'}]}])['token']
    store.close()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0)); port=sock.getsockname()[1]
    env={'PATH':os.environ['PATH'],'PYTHONPATH':os.path.join(os.getcwd(),'src'),'HOME':str(tmp_path),
         'USERIO_DB_PATH':str(tmp_path/'state.sqlite'),'USERIO_API_TOKEN':'fixture',
         'USERIO_AI_ENDPOINT':'http://127.0.0.1:1','USERIO_AI_TOKEN':'fixture','USERIO_AI_MODEL':'fixture',
         'USERIO_PORT':str(port),'USERIO_OWNER_SEED_FILE':str(tmp_path/'absent'),
         'USERIO_CONNECTORS_V1':json.dumps([{'user_id':owner,'account_ref':account,'adapter':'dion-history'}])}
    script="""from universal_userio import dion_chat, runtime
class Client:
 def history(self, peer, *, after, limit):
  assert (peer,after,limit)==('room','',2)
  return {'messages':[{'message_id':'m1','conversation_id':'room','creator_id':'peer','created_at':'2026-11-26T12:00:00Z','content':'fixture'}]}
dion_chat._client=lambda *args:(Client(),{'provider_user_id':'user'})
runtime.main()
"""
    proc=subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON',sys.executable),'-c',script],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    def call(refresh=False,cursor=''):
        body={'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':'userio.messenger.history',
            'arguments':{'account_ref':account,'conversation_id':chat,'refresh':refresh,'cursor':cursor,'limit':2}}}
        req=Request(f'http://127.0.0.1:{port}/mcp',data=json.dumps(body).encode(),
                    headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
        with urlopen(req,timeout=2) as response:return json.load(response)['result']['structuredContent']
    try:
        for _ in range(150):
            try: page=call(True);break
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else: raise AssertionError('runtime startup failed')
        assert page['ok'] and page['fresh'] and page['partial'] and not page['next_cursor']
        assert page['messages'][0]['source']['provider_message_id']=='m1'
        assert not call(True,'unknown')['ok']
        stored=call(); assert stored['ok'] and not stored['fresh']
        assert any(x['source']['provider_message_id']=='m1' for x in stored['messages'])
    finally:
        proc.send_signal(signal.SIGINT);proc.wait(timeout=10);proc.stderr.close()
