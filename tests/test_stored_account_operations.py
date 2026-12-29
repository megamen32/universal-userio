"""Account operations of a Telegram account that has no v1 connector."""
import time
from types import SimpleNamespace

import pytest

from universal_userio.connector_contract import ConnectorRegistry
from universal_userio.contracts import ConversationPolicy, InboxMessage
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.scoped_permissions import enforce
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT, PEER, KEY = 'telegram:1', '101', 'a' * 32


class TelegramOutbox:
    def contact_resolution_status(self, account_ref):
        return {'resolvable': True, 'reason': ''}

    def resolve_contact(self, identifier, *, account_ref):
        return {'peer_id': PEER, 'name': 'Катя', 'username': identifier}

    def send_reply(self, **kwargs):
        return f"telegram-qr:account-5:77:{kwargs['draft_id']}"


@pytest.fixture
def world(tmp_path):
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite3')
    user = store.default_user_id
    store.register_account(account_id=ACCOUNT, provider='telegram', display_name='Telegram', enabled=True,
                           can_read=True, can_reply=True, credential_ref='telegram-qr:account-5', user_id=user)
    service = UserIOService(store, object(), object(), telegram_outbox=TelegramOutbox())
    surface = UserIOMcpSurface(store, service)

    def read(operation, **args):
        return surface.dispatch('userio.messenger.account_read',
                                {'account_ref': ACCOUNT, 'operation': operation, **args})

    def message(mid, body, *, direction='incoming', at=None):
        store.ingest(InboxMessage('telegram', f'{ACCOUNT}|{PEER}:{mid}', PEER, body, at or time.time(),
                                  peer_id=PEER, conversation_kind='direct', direction=direction),
                     conversation_id='chat1', policy=ConversationPolicy('fixture'), account_ref=ACCOUNT, user_id=user)
    return store, surface, read, message


def test_flags_name_only_what_works(world):
    flags = world[2]('flags')['flags']
    assert {name for name, can in flags.items() if can} == {
        'account_events', 'reconcile', 'history_page', 'profile', 'conversation',
        'first_contact', 'read_receipts'}


def test_feed_has_both_directions_and_reads_but_no_old_history(world):
    store, _, read, message = world
    message(1, 'до подписки')
    first = read('account_events', after=0)['result']
    assert first == {'head': 0, 'next_cursor': 0, 'events': [], 'gap': False}
    message(2, 'привет')
    message(3, 'ответ', direction='outgoing')
    message(4, 'импорт', at=time.time() - 200000)
    store.telegram_mirror_state(account_ref=ACCOUNT, peer_id=PEER, read_outbox_max_id=3,
                               user_id=store.default_user_id)
    page = read('account_events', after=0)['result']
    assert [event['type'] for event in page['events']] == ['incoming', 'outgoing', 'read']
    incoming, _, seen = page['events']
    assert incoming['message']['text'] == 'привет' and incoming['message']['sender'] == 101
    assert (incoming['message']['message_ref'], incoming['message']['peer_ref']) == ('2', PEER)
    assert (seen['peer_ref'], seen['through']) == (PEER, '3')
    assert page['next_cursor'] == page['head'] == 3
    assert read('account_events', after=3)['result']['events'] == []
    assert read('account_events', after=1, limit=1)['result']['next_cursor'] == 2
    assert read('account_events', after=9)['result']['gap'] is True


def test_long_absence_is_a_gap_not_a_silent_loss(world):
    store, _, read, message = world
    read('account_events', after=0)
    message(2, 'раз')
    message(3, 'два')
    store._connection.execute('UPDATE account_feed SET at=0')
    store._connection.commit()
    assert read('account_events', after=1)['result'] == {
        'head': 2, 'next_cursor': 2, 'events': [], 'gap': True}
    message(4, 'три')
    assert [e['message']['text'] for e in read('account_events', after=2)['result']['events']] == ['три']


def test_history_is_newest_first_and_pages(world):
    _, _, read, message = world
    assert read('history_page', peer_ref='999')['result'] == {'messages': [], 'next_cursor': None}
    for mid in (1, 2, 3):
        message(mid, str(mid), at=1000 + mid)
    page = read('history_page', peer_ref=PEER, limit=2)['result']
    assert [m['text'] for m in page['messages']] == ['3', '2']
    rest = read('history_page', peer_ref=PEER, limit=2, cursor=page['next_cursor'])['result']
    assert [m['text'] for m in rest['messages']] == ['1'] and rest['next_cursor'] is None


def test_first_contact_by_name_then_by_number_and_its_reconciliation(world):
    store, surface, read, _ = world
    assert read('conversation', peer_ref=PEER)['ok'] is False
    profile = read('profile', peer_ref=PEER, identifier='katya')['result']['profile']
    assert profile == {'id': 101, 'name': 'Катя', 'username': 'katya'}
    chat = read('conversation', peer_ref=PEER)['result']['conversation_id']
    assert read('reconcile', peer_ref=PEER, request_id=KEY)['result']['status'] == 'absent'
    draft = surface.dispatch('userio.messages.prepare', {
        'account_ref': ACCOUNT, 'conversation_id': chat, 'text': 'Здравствуйте', 'request_id': KEY})
    assert draft['conversation_id'] == chat, draft
    assert read('reconcile', peer_ref=PEER, request_id=KEY)['result']['status'] == 'absent'
    for receipt in (f"telegram-qr:account-5:77:{draft['draft_id']}", f'telegram-history:{ACCOUNT}|{PEER}:77', '77'):
        with store._connection:
            store._connection.execute("UPDATE drafts SET status='approved',outbox_receipt=? WHERE id=?",
                                      (receipt, draft['draft_id']))
        assert read('reconcile', peer_ref=PEER, request_id=KEY)['result'] == {
            'status': 'sent', 'message_ref': '77', 'peer_ref': PEER}


def test_a_connector_that_only_sends_leaves_the_rest_to_the_store(world):
    store, surface, read, message = world
    sender = SimpleNamespace(capabilities=lambda: ['reply', 'contact.resolve', 'download'])
    surface._service.connector_registry = ConnectorRegistry({(store.default_user_id, ACCOUNT): [sender]})
    flags = read('flags')['flags']
    assert all(flags[name] for name in ('account_events', 'reconcile', 'history_page', 'profile', 'first_contact'))
    assert not any(flags[name] for name in ('search_groups', 'join_group', 'forward', 'delete_own'))
    read('account_events', after=0)
    message(2, 'привет')
    assert [e['type'] for e in read('account_events', after=0)['result']['events']] == ['incoming']
    sender.capabilities = lambda: ['account_events']
    assert {name for name, can in read('flags')['flags'].items() if can} == {'account_events'}


def test_scoped_token_needs_the_whole_account(world):
    store = world[0]
    user, tokens = store.default_user_id, PersonalTokens(store)

    def principal(access, chats):
        made = tokens.create(user, 'Fixture', scope='scoped_messenger',
                             grants=[{'account_ref': ACCOUNT, 'access': access, 'chats': chats}])
        return store.authenticate_token(made['token'])
    args = {'account_ref': ACCOUNT, 'operation': 'account_events'}
    enforce(store, principal('read_only', None), 'userio.messenger.account_read', args)
    enforce(store, principal('read_write', None), 'userio.messenger.account_write', args)
    with pytest.raises(PermissionError, match='read_only'):
        enforce(store, principal('read_only', None), 'userio.messenger.account_write', args)
    world[3](1, 'чат')
    some = principal('read_write', [{'conversation_id': 'chat1', 'access': 'read_write'}])
    with pytest.raises(PermissionError, match='account_scope_required'):
        enforce(store, some, 'userio.messenger.account_read', args)


def test_a_forward_is_reconciled_under_the_key_it_was_sent_with():
    from universal_userio import account_operations
    keys = []
    registry = SimpleNamespace(
        has_account=lambda *_: True, advertised=lambda *_: [(None, {'forward', 'reconcile'})],
        execute=lambda _user, _account, operation, data: keys.append((operation, data['request_id'])) or {})
    yes = SimpleNamespace(capability_enabled=lambda *_, **__: True, send_enabled=lambda **_: True)
    api = SimpleNamespace(
        user='owner', store=yes, service=SimpleNamespace(connector_registry=registry), _allow=lambda *_: None,
        principal=SimpleNamespace(messenger_grants=None, read_only=False),
        _account=lambda _ref: {'capabilities': ['reply']})
    account_operations.run(api, 'account_write', ACCOUNT, 'forward', confirm=True, peer_ref=PEER, request_id=KEY,
                           original={'peer_ref': '7', 'message_ref': '1'}, text='hi')
    account_operations.run(api, 'account_read', ACCOUNT, 'reconcile', peer_ref=PEER, request_id=KEY)
    assert [name for name, _ in keys] == ['forward', 'reconcile'] and keys[0][1] == keys[1][1]


def test_event_native_projection_failure_does_not_skip_event_or_advance_cursor(world):
    import json
    from universal_userio.source_projection import canonical_author, canonical_source
    store,_,read,message=world
    assert read('account_events',after=0)['result']['head']==0
    message(2,'synthetic incoming')
    expected=read('account_events',after=0)
    assert len(expected['result']['events'])==1
    calls=[]
    fail=False
    def evaluate(raw):
        req=json.loads(raw)
        kind=req['operation'].removeprefix('message.project_')
        calls.append((kind,req['input'][kind]['peer_id']))
        if fail and kind=='source':
            raise RuntimeError('private synthetic binder error')
        project=canonical_author if kind=='author' else canonical_source
        result=project(**req['input'][kind],routing=req['input']['routing'])
        return json.dumps({'version':1,'request_id':req['request_id'],'ok':True,'result':result}).encode()
    store._core_read_evaluator=evaluate
    assert read('account_events',after=0)==expected
    assert calls==[('author',PEER),('source',PEER)]
    fail=True
    assert read('account_events',after=0)=={'ok':False,'error':'unknown'}
    fail=False
    assert read('account_events',after=0)==expected
    assert calls==[('author',PEER),('source',PEER)]*3
