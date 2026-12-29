"""Reusable HTTP/JSON conformance examples against an isolated fake, not live accounts."""
import pytest

from connector_http_conformance import LoopbackConnector, SyntheticAdapter
from universal_userio.connector_contract import ConnectorError, ConnectorRegistry
from universal_userio.contracts import InboxMessage, UserPrincipal
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

READ_ACCOUNT, WRITE_ACCOUNT = 'qa-read-account', 'qa-write-account'
READ_PEER, WRITE_PEER = 'qa-read-peer', 'qa-write-peer'
ORIGINAL = 'qa-original-draft-00001'


@pytest.fixture
def world(tmp_path):
    read = SyntheticAdapter(READ_ACCOUNT, READ_PEER, ['channels.read'])
    write = SyntheticAdapter(WRITE_ACCOUNT, WRITE_PEER, ['channels.read','reply','reconcile'])
    with LoopbackConnector(read) as read_http, LoopbackConnector(write) as write_http:
        store=SQLiteUserIOStore(tmp_path/'conformance.sqlite')
        try:
            user=store.default_user_id
            service=UserIOService(store,None,None)
            registry=ConnectorRegistry({(user,READ_ACCOUNT):[read_http.connector],
                                        (user,WRITE_ACCOUNT):[write_http.connector]})
            service.connector_registry=registry
            for adapter,writable in ((read,False),(write,True)):
                store.register_account(account_id=adapter.account_ref,provider='synthetic',
                    display_name='QA connector',can_read=True,can_reply=writable,
                    credential_ref='synthetic-fixture',user_id=user)
                adapter.conversation_id,_=service.receive(InboxMessage('synthetic',
                    adapter.peer_ref+':1',adapter.peer_ref,'source text',1,peer_id=adapter.peer_ref),
                    route_id='synthetic', account_ref=adapter.account_ref,user_id=user)
                store.set_conversation_account(adapter.conversation_id,adapter.account_ref,user_id=user)
            assert read.conversation_id!=write.conversation_id
            yield store,service,registry,read_http,write_http
        finally:
            store.close()


def test_one_existing_registry_routes_two_capability_sets_without_mixing_accounts(world):
    store,service,registry,read,write=world
    user=store.default_user_id
    assert read.connector.capabilities()==['channels.read']
    assert write.connector.capabilities()==['channels.read','reply','reconcile']
    surface=UserIOMcpSurface(store,service)
    for endpoint in (read,write):
        result=surface.dispatch('userio.channels.read',{'chat_id':endpoint.adapter.conversation_id})
        assert result['ok'] and result['chat']['id']==endpoint.adapter.conversation_id
        assert endpoint.requests, 'configured account must reach its own HTTP connector'
        assert endpoint.requests[-1]['account_ref']==endpoint.adapter.account_ref
        assert endpoint.requests[-1]['input']=={'chat_id':endpoint.adapter.conversation_id}
        endpoint.assert_wire()
    count=read.effect_count
    with pytest.raises(ConnectorError,match='unsupported_operation'):
        registry.execute(user,READ_ACCOUNT,'reply',{'kind':'draft','peer_ref':READ_PEER},
                         request_id=ORIGINAL)
    assert not read.mutations and read.effect_count==count
    assert not write.mutations
    # The client may not borrow a different account's discovery or route.
    with pytest.raises(ConnectorError,match='unavailable'):
        registry.execute('another-user',WRITE_ACCOUNT,'channels.read',{'chat_id':'other'})
    assert not write.mutations


@pytest.mark.parametrize('failure,expected',[
    ('discovery_version','unavailable'),
    ('execute_version','unknown'),
    ('wrong_request','unknown'),
    ('bad_ok','unknown'),
    ('unknown_error_code','unknown'),
    ('forbidden_none','forbidden'),
])
def test_wire_version_identity_and_errors_fail_closed(world,failure,expected):
    store,_,registry,_,write=world
    write.adapter.fault=failure
    with pytest.raises(ConnectorError,match=expected) as exc:
        registry.execute(store.default_user_id,WRITE_ACCOUNT,'reply',
            {'kind':'draft','peer_ref':WRITE_PEER,'conversation_id':write.adapter.conversation_id,
             'text':'qa test only','reply_to':None,'attachments':[]},
            request_id=ORIGINAL+':1')
    assert exc.value.effect==('none' if failure=='forbidden_none' else 'unknown')
    assert write.effect_count==0
    assert len(write.mutations)==(0 if failure=='discovery_version' else 1)


def test_exact_account_chat_scope_denies_before_connector_io(world):
    store,service,_,read,write=world
    principal=UserPrincipal(store.default_user_id,'qa','user',messenger_accounts=(READ_ACCOUNT,),
        messenger_grants=({'account_ref':READ_ACCOUNT,'access':'read_only','chats':None},))
    surface=UserIOMcpSurface(store,service,principal)
    count=(len(read.requests),len(write.requests),read.discoveries,write.discoveries)
    assert not surface.dispatch('userio.channels.read',{'chat_id':write.adapter.conversation_id})['ok']
    assert not surface.dispatch('userio.channels.read',{'chat_id':'not-owned'})['ok']
    assert count==(len(read.requests),len(write.requests),read.discoveries,write.discoveries)
    # Direct connector boundary also refuses a wrong native peer pre-effect;
    # this is in addition to, not instead of, gateway authorization.
    with pytest.raises(ConnectorError,match='forbidden') as exc:
        world[2].execute(store.default_user_id,WRITE_ACCOUNT,'reply',
            {'kind':'draft','peer_ref':'wrong-peer','conversation_id':write.adapter.conversation_id,
             'text':'qa','reply_to':None,'attachments':[]},request_id=ORIGINAL+':1')
    assert exc.value.effect=='none' and write.effect_count==0


def test_lost_draft_ack_readback_original_identity_no_second_effect(world):
    store,service,_,read,write=world
    surface=UserIOMcpSurface(store,service)
    draft=surface.dispatch('userio.messages.prepare',{'conversation_id':write.adapter.conversation_id,
        'text':'qa message','request_id':ORIGINAL})
    assert draft['ok'],draft
    args={'draft_id':draft['draft_id'],'confirm':True,'expected_text':'qa message',
          'expected_chat_id':write.adapter.conversation_id,'expected_attachments':[]}
    write.adapter.fault='lost_ack'
    assert not surface.dispatch('userio.messages.send',args)['ok']
    assert store.draft(draft['draft_id']).status=='sending'
    pushed=write.mutations[0]
    assert pushed['request_id'].startswith(draft['draft_id']+':')
    assert pushed['input']['peer_ref']==WRITE_PEER
    assert write.effect_count==1
    write.adapter.fault=None
    # Existing account-read reconcile contract takes original client key and
    # maps it to the original draft identity, never replays a provider write.
    query={'account_ref':WRITE_ACCOUNT,'operation':'reconcile',
           'conversation_id':write.adapter.conversation_id,'request_id':ORIGINAL}
    result=surface.dispatch('userio.messenger.account_read',query)
    assert result['ok'] and result['result']=={'status':'sent','peer_ref':WRITE_PEER,
                                               'message_ref':'qa-native-1'},result
    assert write.requests[-1]['input']['request_id']==draft['draft_id']
    assert write.requests[-1]['operation']=='reconcile'
    assert surface.dispatch('userio.messenger.account_read',query)['result']==result['result']
    # Core draft acceptance is a separate journal transition; do not fake it.
    assert not surface.dispatch('userio.messages.send',args)['ok']
    assert write.effect_count==1 and len(write.mutations)==1 and not read.mutations
    write.assert_wire()


def test_conflicting_capabilities_fail_before_effect(world):
    store,_,_,read,write=world
    registry=ConnectorRegistry({(store.default_user_id,WRITE_ACCOUNT):[write.connector,write.connector]})
    with pytest.raises(ConnectorError,match='invalid_request'):
        registry.execute(store.default_user_id,WRITE_ACCOUNT,'reply',{},request_id=ORIGINAL)
    assert not write.mutations and write.effect_count==0


def test_advertised_reply_is_not_permission_and_peer_readback_must_match(world):
    store,service,_,read,write=world
    owner=UserIOMcpSurface(store,service)
    prepared=owner.dispatch('userio.messages.prepare',{'conversation_id':write.adapter.conversation_id,
        'text':'qa read-only refusal','request_id':'qa-readonly-draft-001'})
    assert prepared['ok']
    principal=UserPrincipal(store.default_user_id,'qa','user',read_only=True,
        messenger_accounts=(WRITE_ACCOUNT,),messenger_grants=({'account_ref':WRITE_ACCOUNT,
        'access':'read_only','chats':None},))
    surface=UserIOMcpSurface(store,service,principal)
    assert 'reply' in write.connector.capabilities()
    before=(len(write.requests),write.discoveries)
    assert not surface.dispatch('userio.messages.send',{'draft_id':prepared['draft_id'],
        'confirm':True,'expected_text':'qa read-only refusal',
        'expected_chat_id':write.adapter.conversation_id,'expected_attachments':[]})['ok']
    assert before==(len(write.requests),write.discoveries)
    # Contradictory account/peer readback cannot accidentally select another
    # ledger. The configured account may discover, but must not execute.
    before_requests=len(write.requests)
    assert not owner.dispatch('userio.messenger.account_read',{'account_ref':WRITE_ACCOUNT,
        'operation':'reconcile','conversation_id':write.adapter.conversation_id,
        'peer_ref':READ_PEER,'request_id':'qa-readonly-draft-001'})['ok']
    assert len(write.requests)==before_requests and not read.mutations and not write.mutations
