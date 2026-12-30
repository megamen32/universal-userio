"""Native-confirmed mirror reads preserve legacy row identities after hydration."""
from account_bindings import bind_messenger
import io
import json

import pytest

from universal_userio.contracts import InboxMessage
from universal_userio.messenger import Messenger
from universal_userio.messenger_telegram_mirror import TelegramMirrorProvider
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

REF, PEER, NATIVE = 'telegram:900000103', '4242', '77'


@pytest.fixture
def legacy_mirror(tmp_path, monkeypatch):
    monkeypatch.setenv('USERIO_API_TOKEN', 'fixture')
    store = SQLiteUserIOStore(tmp_path / 'mirror.sqlite3')
    service = UserIOService(store, object(), object())
    store.register_account(account_id=REF, provider='telegram', display_name='Test',
                           can_read=True, can_reply=True, credential_ref='telegram-qr:test')
    source = InboxMessage('telegram', PEER + ':' + NATIVE, PEER, 'retained body', 100,
                          peer_id=PEER, conversation_kind='direct', reconciliation=True)
    cid, _ = service.receive(source, route_id='telegram', account_ref=REF)
    with store._connection:
        store._connection.execute('UPDATE messages SET message_id=? WHERE conversation_id=?',
                                  (PEER + ':' + NATIVE, cid))
    service.receive(source, route_id='telegram', account_ref=REF)
    requests = []

    def opener(request, timeout=None):
        requests.append(json.loads(request.data))
        return io.BytesIO(json.dumps({'account_id': REF, 'peer_id': PEER,
            'message_ids': [77], 'fetched': 1, 'oldest_id': 77, 'has_more': False,
            'provider_read_acknowledged': False, 'scan': True}).encode())

    provider = TelegramMirrorProvider(service, REF, store.default_user_id, opener=opener)
    bind_messenger(service, REF, provider)
    yield store, service, provider, cid, requests
    store.close()


@pytest.mark.parametrize('operation', ['history', 'resolve'])
def test_fresh_native_confirmed_read_keeps_legacy_source(legacy_mirror, operation):
    store, service, provider, cid, requests = legacy_mirror
    api = Messenger(store, service, store.owner())
    result = (api.history(REF, cid, refresh=True) if operation == 'history'
              else api.resolve(REF, PEER, NATIVE))
    assert result['fresh'] is True and result['provider_read_acknowledged'] is False
    value = result['messages'][0] if operation == 'history' else result['message']
    assert value['source']['message_id'] == PEER + ':' + NATIVE
    assert value['source']['provider_message_id'] == NATIVE
    assert value['source']['conversation_id'] == cid
    assert value['text'] == 'retained body'
    assert len(requests) == 1 and requests[0]['scan'] is True
    assert store._connection.execute('SELECT count(*) FROM messages').fetchone()[0] == 1


@pytest.mark.parametrize('operation', ['history', 'message'])
def test_legacy_lookup_rejects_row_in_another_conversation(legacy_mirror, operation):
    store, _, provider, cid, _ = legacy_mirror
    with store._connection:
        store._connection.execute('UPDATE messages SET conversation_id=?', ('different-conversation',))
    kwargs = {'peer_id': PEER, 'conversation_id': cid}
    if operation == 'message':
        kwargs['provider_message_id'] = NATIVE
    with pytest.raises(ValueError, match='fresh Telegram projection missing'):
        getattr(provider, operation)(**kwargs)


def test_history_uses_capability_registry_without_changing_evidence(legacy_mirror):
    store, service, provider, cid, _ = legacy_mirror
    api = Messenger(store, service, store.owner())
    calls=[]
    original=service.connector_registry.execute
    def execute(*args,**kwargs):
        calls.append(args[2]); return original(*args,**kwargs)
    service.connector_registry.execute=execute
    page=api.history(REF,cid,refresh=True)
    assert calls==['history.refresh']
    assert page['projection_complete'] is True and page['exhausted'] is False
    assert page['coverage']=='bounded_native_history_page' and page['provider_read_acknowledged'] is False


def test_mirror_late_foreign_projection_and_explicit_denial_fail_closed(legacy_mirror,monkeypatch):
    import copy
    from universal_userio.connector_contract import ConnectorRegistry
    store,service,provider,cid,requests=legacy_mirror
    api=Messenger(store,service,store.owner())
    page=provider.history(peer_id=PEER,conversation_id=cid,limit=5)
    bad=copy.deepcopy(page['messages'][0]);bad['source']['peer_id']='999'
    page['messages'].append(bad)
    monkeypatch.setattr(provider,'history',lambda **kw:page)
    with pytest.raises(ValueError,match='invalid_provider_history'):
        api.history(REF,cid,limit=5,refresh=True)
    assert store._connection.execute('SELECT count(*) FROM messages').fetchone()[0]==1
    class Refusal:
        def capabilities(self):return ['history.refresh']
        def execute(self,req):return {'version':1,'request_id':req['request_id'],'ok':False,'error':{'code':'forbidden'}}
    service.connector_registry=ConnectorRegistry({(store.owner().user_id,REF):[Refusal()]})
    before=len(requests)
    with pytest.raises(ValueError,match='forbidden'):api.history(REF,cid,refresh=True)
    assert len(requests)==before


def test_external_mcp_mirror_evidence_through_existing_boundary(tmp_path):
    import os,signal,socket,subprocess,sys,time
    from urllib.error import URLError
    from urllib.request import Request,urlopen
    from universal_userio.personal_tokens import PersonalTokens
    store=SQLiteUserIOStore(tmp_path/'state.sqlite');owner=store.owner().user_id
    store.register_account(account_id=REF,provider='telegram',display_name='fixture',can_read=True,can_reply=False,credential_ref='telegram-qr:test')
    service=UserIOService(store,None,None)
    chat,_=service.receive(InboxMessage('telegram',REF+'|'+PEER+':77',PEER,'fixture',100,peer_id=PEER,conversation_kind='direct',reconciliation=True),route_id='telegram',account_ref=REF)
    token=PersonalTokens(store).create(owner,'fixture',scope='scoped_messenger',grants=[{'account_ref':REF,'access':'read_only',
        'chats':[{'conversation_id':chat,'access':'read_only'}]}])['token'];store.close()
    with socket.socket() as sock:sock.bind(('127.0.0.1',0));port=sock.getsockname()[1]
    env={'PATH':os.environ['PATH'],'PYTHONPATH':os.path.join(os.getcwd(),'src'),'HOME':str(tmp_path),
         'USERIO_DB_PATH':str(tmp_path/'state.sqlite'),'USERIO_API_TOKEN':'fixture','USERIO_AI_ENDPOINT':'http://127.0.0.1:1',
         'USERIO_AI_TOKEN':'fixture','USERIO_AI_MODEL':'fixture','USERIO_PORT':str(port),'USERIO_OWNER_SEED_FILE':str(tmp_path/'absent')}
    script="""import io,json
from universal_userio import runtime
from universal_userio.messenger_telegram_mirror import TelegramMirrorProvider
orig=runtime.build_service
def build(env):
 s=orig(env);ref='telegram:900000103';peer='4242'
 def opener(req,timeout=None):
  return io.BytesIO(json.dumps({'account_id':ref,'peer_id':peer,'message_ids':[77],'fetched':1,'oldest_id':77,'has_more':False,'provider_read_acknowledged':False,'scan':True}).encode())
 from universal_userio.account_binding import bind_messenger as _bind
 _bind(s,ref,TelegramMirrorProvider(s,ref,s._store.owner().user_id,opener=opener))
 return s
runtime.build_service=build
runtime.main()
"""
    proc=subprocess.Popen([os.environ.get('USERIO_TEST_PYTHON',sys.executable),'-c',script],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.PIPE)
    body={'jsonrpc':'2.0','id':1,'method':'tools/call','params':{'name':'userio.messenger.history','arguments':{'account_ref':REF,'conversation_id':chat,'refresh':True}}}
    req=Request(f'http://127.0.0.1:{port}/mcp',data=json.dumps(body).encode(),headers={'Authorization':'Bearer '+token,'Content-Type':'application/json'})
    try:
        for _ in range(150):
            try:
                with urlopen(req,timeout=2) as response:page=json.load(response)['result']['structuredContent']
                break
            except URLError:
                if proc.poll() is not None:raise AssertionError(proc.stderr.read().decode())
                time.sleep(.02)
        else:raise AssertionError('runtime startup failed')
        assert page['ok'] and page['fresh'] and page['projection_complete'] and not page['exhausted']
        assert page['coverage']=='bounded_native_history_page' and page['provider_read_acknowledged'] is False
        assert page['messages'][0]['source']['provider_message_id']=='77'
    finally:
        proc.send_signal(signal.SIGINT);proc.wait(timeout=10);proc.stderr.close()
