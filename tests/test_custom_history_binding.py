"""Legacy injected history provider stays available through capability routing."""
from account_bindings import bind_messenger
import json
import os
import signal
import socket
import subprocess
import sys
import time
from urllib.error import URLError
from urllib.request import Request, urlopen

import pytest
from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_injected_provider_uses_registry(tmp_path):
    store=SQLiteUserIOStore(tmp_path/'state.sqlite');owner=store.owner().user_id
    store.register_account(account_id='matrix:fixture',provider='matrix',display_name='fixture',can_read=True,can_reply=False,credential_ref='fixture')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('matrix','m0','peer','seed',1,peer_id='room'),route_id='matrix',account_ref='matrix:fixture')
    class Provider:
        authorized_user=owner
        operations={'history'}
        def history(self,**kwargs):return {'messages':[],'next_cursor':'','partial':True}
        def import_projection(self,*args,**kwargs):raise AssertionError('empty page')
    bind_messenger(service, 'matrix:fixture', Provider())
    calls=[]; original=service.connector_registry.execute
    def execute(*args,**kwargs):calls.append(args[2]);return original(*args,**kwargs)
    service.connector_registry.execute=execute
    result=UserIOMcpSurface(store,service).dispatch('userio.messenger.history',{'account_ref':'matrix:fixture','conversation_id':chat,'refresh':True})
    assert result['ok'] and result['fresh'] and result['partial']
    assert calls==['history.refresh']


@pytest.mark.parametrize('mode', ['legacy', 'refusal', 'bad_v1', 'import_error', 'history_error'])
def test_external_injected_history_and_explicit_shadow(tmp_path, mode):
    from universal_userio.personal_tokens import PersonalTokens
    store=SQLiteUserIOStore(tmp_path/'state.sqlite'); owner=store.owner().user_id
    ref='matrix:fixture'
    store.register_account(account_id=ref,provider='matrix',display_name='fixture',can_read=True,can_reply=False,credential_ref='fixture')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('matrix','m0','peer','seed',1,peer_id='room'),route_id='matrix',account_ref=ref)
    token=PersonalTokens(store).create(owner,'fixture',scope='scoped_messenger',grants=[{'account_ref':ref,'access':'read_only',
        'chats':[{'conversation_id':chat,'access':'read_only'}]}])['token']; store.close()
    with socket.socket() as sock:
        sock.bind(('127.0.0.1',0)); port=sock.getsockname()[1]
    env={'PATH':os.environ['PATH'],'PYTHONPATH':os.path.join(os.getcwd(),'src'),'HOME':str(tmp_path),
         'USERIO_DB_PATH':str(tmp_path/'state.sqlite'),'USERIO_API_TOKEN':'fixture','USERIO_AI_ENDPOINT':'http://127.0.0.1:1',
         'USERIO_AI_TOKEN':'fixture','USERIO_AI_MODEL':'fixture','USERIO_PORT':str(port),'USERIO_OWNER_SEED_FILE':str(tmp_path/'absent'),
         'TEST_MODE':mode,'TEST_EFFECTS':str(tmp_path/'effects')}
    script="""import os
from universal_userio import runtime
from universal_userio.connector_contract import ConnectorRegistry
orig=runtime.build_service
def build(env):
 s=orig(env); ref='matrix:fixture'; user=s._store.owner().user_id; mode=os.environ['TEST_MODE']
 def effect(value):
  with open(os.environ['TEST_EFFECTS'],'a') as f: f.write(value+'\\n')
 class Provider:
  authorized_user=user
  operations={'history'}
  def history(self,**kw):
   effect('history:'+kw['peer_id'])
   if mode=='history_error': raise ValueError('custom_history_failure')
   return {'messages':[{'opaque':42}],'next_cursor':'custom','partial':True,'custom_metadata':{'value':7}}
  def import_projection(self,projection,**kw):
   effect('import:'+kw['peer_id'])
   if mode=='import_error': raise ValueError('custom_import_failure')
 from universal_userio.account_binding import bind_messenger as _bind
 _bind(s,ref,Provider())
 if mode in ('refusal','bad_v1'):
  class Connector:
   def capabilities(self): return ['history.refresh']
   def execute(self,req):
    if mode=='refusal': return {'version':1,'request_id':req['request_id'],'ok':False,'error':{'code':'forbidden'}}
    return {'version':1,'request_id':req['request_id'],'ok':True,'result':{'messages':[]}}
  s.connector_registry=ConnectorRegistry({(user,ref):[Connector()]})
 return s
runtime.build_service=build
runtime.main()
"""
    proc=subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON',sys.executable),'-c',script],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    body={'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':'userio.messenger.history','arguments':{'account_ref':ref,'conversation_id':chat,'refresh':True}}}
    req=Request(f'http://127.0.0.1:{port}/mcp',data=json.dumps(body).encode(),headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
    try:
        for _ in range(150):
            try:
                with urlopen(req,timeout=2) as response: result=json.load(response)['result']['structuredContent']
                break
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else: raise AssertionError('runtime startup failed')
        effects=(tmp_path/'effects').read_text().splitlines() if (tmp_path/'effects').exists() else []
        if mode=='legacy':
            assert result['ok'] and result['custom_metadata']=={'value':7} and result['next_cursor']=='custom'
            assert effects==['history:room','import:room']
        elif mode in ('refusal','bad_v1'):
            assert not result['ok'] and effects==[]
            if mode=='refusal': assert 'forbidden' in str(result)
        else:
            assert not result['ok'] and ('custom_import_failure' if mode=='import_error' else 'custom_history_failure') in str(result)
            assert effects==(['history:room','import:room'] if mode=='import_error' else ['history:room'])
    finally:
        proc.send_signal(signal.SIGINT); proc.wait(timeout=10); proc.stderr.close()
