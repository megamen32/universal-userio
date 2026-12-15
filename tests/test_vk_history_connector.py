"""Offline VK history through the existing provider and v1 connector."""
import pytest
from universal_userio.contracts import InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def test_legacy_and_registered_vk_history_parity(tmp_path, monkeypatch):
    from universal_userio.account_connections import vk_personal_message
    calls=[]
    class Client:
        def identity(self): return 42
        def history(self, peer, *, count, offset):
            calls.append((peer,count,offset))
            return [{'id':n,'peer_id':111,'from_id':7,'out':0,'date':1700000000+n,'text':f' row {n} '}
                    for n in [5,4,3,2,1][offset:offset+count]]
    monkeypatch.setattr('universal_userio.account_connections._vk_personal_client',lambda *a,**k:(Client(),42))
    store=SQLiteUserIOStore(tmp_path/'state.sqlite');owner=store.owner().user_id
    store.register_account(account_id='vk:42',provider='vk',display_name='fixture',can_read=True,can_reply=False,credential_ref='connector:fixture')
    service=UserIOService(store,None,None)
    seed=vk_personal_message(account_id='vk:42',peer_id=111,row={'id':8,'peer_id':111,'from_id':7,'out':0,'date':1700000008,'text':'seed'},reconciled=True)
    chat,_=service.receive(seed,route_id='vk',account_ref='vk:42')
    class LocalMedia:
        def capabilities(self): return ['http.media.download']
    service.connector_registry.local_media_factories['vk'] = lambda *_: LocalMedia()
    assert service.connector_registry.select_local_media(store,owner,'vk:42','vk','http.media.download')
    assert not service.connector_registry.has_account(owner,'vk:42')
    from universal_userio.connector_draft import prepare
    with pytest.raises(ValueError, match='account_reply_unavailable'):
        prepare(service, None, {'account_ref':'vk:42'}, owner)
    from universal_userio.messenger import Messenger
    api=Messenger(store,service,store.owner())
    first=api.history('vk:42',chat,limit=2,refresh=True)
    second=api.history('vk:42',chat,limit=2,cursor=first['next_cursor'],refresh=True)
    assert [x['source']['provider_message_id'] for x in first['messages']]==['4','5']
    assert [x['source']['provider_message_id'] for x in second['messages']]==['2','3']
    assert calls==[(111,3,0),(111,3,2)]
    from universal_userio.vk_history_connector import VKHistoryConnector
    from universal_userio.connector_contract import ConnectorRegistry
    service.connector_registry=ConnectorRegistry({(owner,'vk:42'):[VKHistoryConnector(store,service,owner,'vk:42')]})
    surface=UserIOMcpSurface(store,service)
    result=surface.dispatch('userio.messenger.history',{'account_ref':'vk:42','conversation_id':chat,'limit':2,'refresh':True})
    assert result['ok'] and result['messages']==first['messages'] and result['next_cursor']==first['next_cursor']
    import base64,json
    cursor=json.loads(base64.urlsafe_b64decode(first['next_cursor']))
    cursor['peer_id']='112'
    foreign=base64.urlsafe_b64encode(json.dumps(cursor).encode()).decode()
    before=len(calls)
    assert not surface.dispatch('userio.messenger.history',{'account_ref':'vk:42','conversation_id':chat,'limit':2,'refresh':True,'cursor':foreign})['ok']
    assert len(calls)==before


def test_vk_foreign_late_row_refuses_entire_page(tmp_path,monkeypatch):
    from universal_userio.account_connections import vk_personal_message
    from universal_userio.connector_contract import ConnectorRegistry
    from universal_userio.vk_history_connector import VKHistoryConnector
    class Client:
        def identity(self):return 42
        def history(self,peer,*,count,offset):
            return [{'id':5,'peer_id':111,'from_id':7,'out':0,'date':1700000005,'text':'new'},
                    {'id':4,'peer_id':112,'from_id':7,'out':0,'date':1700000004,'text':'foreign'}]
    monkeypatch.setattr('universal_userio.account_connections._vk_personal_client',lambda *a,**k:(Client(),42))
    store=SQLiteUserIOStore(tmp_path/'bad.sqlite');owner=store.owner().user_id
    store.register_account(account_id='vk:42',provider='vk',display_name='fixture',can_read=True,can_reply=False,credential_ref='connector:fixture')
    service=UserIOService(store,None,None)
    seed=vk_personal_message(account_id='vk:42',peer_id=111,row={'id':8,'peer_id':111,'from_id':7,'out':0,'date':1700000008,'text':'seed'},reconciled=True)
    chat,_=service.receive(seed,route_id='vk',account_ref='vk:42')
    service.connector_registry=ConnectorRegistry({(owner,'vk:42'):[VKHistoryConnector(store,service,owner,'vk:42')]})
    result=UserIOMcpSurface(store,service).dispatch('userio.messenger.history',{'account_ref':'vk:42','conversation_id':chat,'refresh':True})
    assert not result['ok']
    assert store.message('vk:42|111:5',source='vk',user_id=owner) is None


def test_explicit_connectors_never_fall_back_to_local_vk(tmp_path,monkeypatch):
    from universal_userio.account_connections import vk_personal_message
    from universal_userio.connector_contract import ConnectorRegistry
    calls=[]
    monkeypatch.setattr('universal_userio.account_connections._vk_personal_client',lambda *a,**k:calls.append('local'))
    store=SQLiteUserIOStore(tmp_path/'deny.sqlite');owner=store.owner().user_id
    store.register_account(account_id='vk:42',provider='vk',display_name='fixture',can_read=True,can_reply=False,credential_ref='connector:fixture')
    service=UserIOService(store,None,None)
    seed=vk_personal_message(account_id='vk:42',peer_id=111,row={'id':8,'peer_id':111,'from_id':7,'out':0,'date':1700000008,'text':'seed'},reconciled=True)
    chat,_=service.receive(seed,route_id='vk',account_ref='vk:42')
    class Connector:
        def __init__(self,ops):self.ops=ops
        def capabilities(self):return self.ops
        def execute(self,req):return {'version':1,'request_id':req['request_id'],'ok':False,'error':{'code':'forbidden'}}
    surface=UserIOMcpSurface(store,service)
    for ops in (['history'],['history.refresh']):
        service.connector_registry.registrations[(owner,'vk:42')]=(Connector(ops),)
        result=surface.dispatch('userio.messenger.history',{'account_ref':'vk:42','conversation_id':chat,'refresh':True})
        assert not result['ok']
    assert not calls


def test_unregistered_vk_second_insert_failure_rolls_back(tmp_path,monkeypatch):
    from universal_userio.account_connections import vk_personal_message
    class Client:
        def identity(self):return 42
        def history(self,peer,*,count,offset):
            return [{'id':n,'peer_id':111,'from_id':7,'out':0,'date':1700000000+n,'text':'row'} for n in (5,4)]
    monkeypatch.setattr('universal_userio.account_connections._vk_personal_client',lambda *a,**k:(Client(),42))
    path=tmp_path/'rollback.sqlite';store=SQLiteUserIOStore(path);owner=store.owner().user_id
    store.register_account(account_id='vk:42',provider='vk',display_name='fixture',can_read=True,can_reply=False,credential_ref='connector:fixture')
    service=UserIOService(store,None,None)
    seed=vk_personal_message(account_id='vk:42',peer_id=111,row={'id':8,'peer_id':111,'from_id':7,'out':0,'date':1700000008,'text':'seed'},reconciled=True)
    chat,_=service.receive(seed,route_id='vk',account_ref='vk:42')
    with store._connection:
        store._connection.execute("CREATE TRIGGER fail_second BEFORE INSERT ON messages WHEN NEW.message_id='vk:42|111:5' BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END")
    assert not service.connector_registry.has_account(owner,'vk:42')
    attempts=[]
    store._connection.set_trace_callback(lambda sql: attempts.append(sql) if 'INSERT OR IGNORE INTO messages' in sql else None)
    result=UserIOMcpSurface(store,service).dispatch('userio.messenger.history',{'account_ref':'vk:42','conversation_id':chat,'refresh':True})
    assert not result['ok'] and len(attempts)>=2
    store.close(); reopened=SQLiteUserIOStore(path)
    assert reopened.message('vk:42|111:4',source='vk',user_id=owner) is None
    assert reopened.message('vk:42|111:5',source='vk',user_id=owner) is None
    assert reopened.message('vk:42|111:8',source='vk',user_id=owner) is not None
    public=UserIOMcpSurface(reopened,UserIOService(reopened,None,None)).dispatch('userio.messenger.history',
        {'account_ref':'vk:42','conversation_id':chat,'limit':10})
    assert public['ok'] and [m['source']['provider_message_id'] for m in public['messages']]==['8']
    reopened.close()


def test_external_http_mcp_vk_refresh_with_synthetic_client(tmp_path):
    import json, os, signal, socket, subprocess, sys, time
    from urllib.error import URLError
    from urllib.request import Request, urlopen
    from universal_userio.account_connections import vk_personal_message
    from universal_userio.personal_tokens import PersonalTokens
    store=SQLiteUserIOStore(tmp_path/'state.sqlite');owner=store.owner().user_id;account='vk:42'
    store.register_account(account_id=account,provider='vk',display_name='fixture',can_read=True,can_reply=False,credential_ref='connector:fixture')
    service=UserIOService(store,None,None)
    seed=vk_personal_message(account_id=account,peer_id=111,row={'id':8,'peer_id':111,'from_id':7,'out':0,'date':1700000008,'text':'seed'},reconciled=True)
    chat,_=service.receive(seed,route_id='vk',account_ref=account)
    token=PersonalTokens(store).create(owner,'fixture',scope='scoped_messenger',grants=[{'account_ref':account,'access':'read_only',
        'chats':[{'conversation_id':chat,'access':'read_only'}]}])['token']
    store.close()
    with socket.socket() as sock: sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
    env={'PATH':os.environ['PATH'],'PYTHONPATH':os.path.join(os.getcwd(),'src'),'HOME':str(tmp_path),
         'USERIO_DB_PATH':str(tmp_path/'state.sqlite'),'USERIO_API_TOKEN':'fixture',
         'USERIO_AI_ENDPOINT':'http://127.0.0.1:1','USERIO_AI_TOKEN':'fixture','USERIO_AI_MODEL':'fixture',
         'USERIO_PORT':str(port),'USERIO_OWNER_SEED_FILE':str(tmp_path/'absent')}
    script="""from universal_userio import account_connections, runtime
class Client:
 def identity(self):return 42
 def history(self,peer,*,count,offset):
  assert peer==111
  return [{'id':n,'peer_id':111,'from_id':7,'out':0,'date':1700000000+n,'text':'row '+str(n)} for n in [5,4,3,2,1][offset:offset+count]]
account_connections._vk_personal_client=lambda *args,**kwargs:(Client(),42)
runtime.main()
"""
    proc=subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON',sys.executable),'-c',script],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    def call(refresh=False,cursor='',conversation=chat):
        body={'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':'userio.messenger.history',
            'arguments':{'account_ref':account,'conversation_id':conversation,'refresh':refresh,'cursor':cursor,'limit':2}}}
        req=Request(f'http://127.0.0.1:{port}/mcp',data=json.dumps(body).encode(),headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
        with urlopen(req,timeout=2) as response:return json.load(response)['result']['structuredContent']
    try:
        for _ in range(150):
            try: first=call(True);break
            except URLError:
                if proc.poll() is not None: raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else:raise AssertionError('runtime startup failed')
        assert first['ok'] and first['fresh'] and first['next_cursor']
        second=call(True,first['next_cursor']);assert second['ok'] and second['fresh']
        assert [m['source']['provider_message_id'] for m in second['messages']]==['2','3']
        stored=call();assert stored['ok'] and not stored['fresh'] and stored['mode']=='stored'
        assert not call(True,'bad-cursor')['ok']
        assert not call(True,conversation='foreign')['ok']
    finally:
        proc.send_signal(signal.SIGINT);proc.wait(timeout=10);proc.stderr.close()
