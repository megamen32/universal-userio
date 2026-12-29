"""Synthetic login and scoped product calls, with no external connector."""
import hashlib
from universal_userio.contracts import InboxMessage, ConversationPolicy
from test_account_links import setup
from test_stored_account_operations import TelegramOutbox, PEER, KEY
from universal_userio.mcp_dispatch import UserIOToolDispatcher
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.service import UserIOService

REF = 'telegram:2'


def test_scoped_product_lifecycle(setup):
    links, owner, _, start, _ = setup
    store = links.store
    def key():
        token = PersonalTokens(store).create(owner.user_id, 'Product', scope='scoped_messenger', grants=[
            dict(account_ref='telegram:1', access='read_only', chats=None)])
        return store.authenticate_token(token['token'])
    one, other = key(), key()
    links.keys = {k.token_id: links.keys[owner.token_id] for k in (one, other)}
    service = UserIOService(store, object(), object(), telegram_outbox=TelegramOutbox())
    api = UserIOToolDispatcher(store, service)
    surface = UserIOMcpSurface(store, service)
    def call(k, tool, **args):
        return api.dispatch('userio.' + tool, args, principal=k)
    def listed(k):
        result = call(k, 'accounts.list')
        assert result == surface.dispatch('userio.accounts.list', {}, principal=k)
        assert 'credential_ref' not in str(result)
        return [a['id'] for a in result['accounts']]
    contact = dict(account_ref=REF, identifier='fixture')
    prepare = dict(**contact, text='Hello', request_id=KEY)
    snapshot = dict(draft_id='missing', confirm=True, expected_text='Hello', expected_chat_id='missing',
                    expected_attachments=[])
    resolve = dict(account_ref=REF, peer_id=PEER, provider_message_id='77')
    reads = ('flags', 'account_events', 'profile', 'conversation', 'history_page', 'reconcile',
             'search_groups', 'own_profile')
    writes = ('join_group', 'forward', 'delete_own', 'set_profile')
    def operation(k, op):
        args = dict(account_ref=REF, operation=op)
        if op in writes:
            return call(k, 'messenger.account_write', **args, confirm=True, request_id=KEY, peer_ref=PEER)
        return call(k, 'messenger.account_read', **args, peer_ref=PEER, request_id=KEY)
    def denied(k):
        assert listed(k) == ['telegram:1']
        for tool, args in [('contacts.resolve', contact), ('messages.prepare', prepare),
                           ('messages.send', snapshot), ('messenger.resolve', resolve)]:
            assert not call(k, tool, **args)['ok'], tool
        for op in reads + writes:
            assert not operation(k, op)['ok'], op
    denied(one)
    denied(other)
    first = links.product(one, 'start', start)
    rid = dict(request_id=first['request_id'])
    browser = dict(**rid, browser='a'*64)
    links.browser('claim', dict(ticket=first['link'].split('#')[1], browser=browser['browser']))
    links.browser('consent', browser)
    links.browser('finish', dict(**browser, account_ref=REF, display_name='Fixture', slot='account-2'))
    assert listed(one) == ['telegram:1', REF]
    manifest = {t['name'] for t in surface.tool_manifest(principal=one)['tools']}
    assert {'userio.messages.prepare', 'userio.messages.send', 'userio.messenger.account_write'} <= manifest
    assert not call(one, 'messages.prepare', **dict(prepare, account_ref='telegram:1'))['ok']
    assert not call(one, 'messenger.unknown', account_ref=REF)['ok']
    flags = operation(one, 'flags')['flags']
    assert flags['first_contact']
    assert call(one, 'contacts.resolve', **contact)['ok']
    draft = call(one, 'messages.prepare', **prepare)
    assert draft['ok'], draft
    snapshot.update(draft_id=draft['draft_id'], expected_chat_id=draft['conversation_id'])
    denied(other)
    sent = call(one, 'messages.send', **snapshot)
    assert sent.get('delivery_confirmed'), sent
    for op in reads[1:] + writes:
        result = operation(one, op)
        assert result['ok'] == flags[op], (op, result)
    assert not any(flags[op] for op in writes + ('search_groups', 'own_profile'))
    user = store.ingress_user(source='telegram', account_id=REF)
    mid = REF + '|' + PEER + ':77'

    class FixtureProvider:
        operations = {'file', 'file_upload', 'reply'}
        def message(self, **args):
            return {'source': dict(message_id=mid, provider_message_id='77', conversation_kind='direct')}

        def import_projection(self, projection, *, conversation_id, **kwargs):
            store.ingest(InboxMessage('telegram', mid, PEER, 'Fixture', 100, peer_id=PEER,
                                      conversation_kind='direct', direction='incoming'),
                         conversation_id=conversation_id, policy=ConversationPolicy('fixture'),
                         account_ref=REF, user_id=user)

    service.messenger_providers[REF] = FixtureProvider()
    found = call(one, 'messenger.resolve', **resolve)
    assert found['ok'], found
    source = dict(account_ref=REF, conversation_id=found['conversation_id'], source_message_id=mid)
    upload = dict(**source, request_id='upload-fixture-0001')
    staged = call(one, 'messenger.upload', **upload, filename='fixture.txt', mime_type='text/plain',
                  data_base64='YQ==', sha256=hashlib.sha256(b'a').hexdigest())
    assert staged['ok'], staged
    proposal = call(one, 'messenger.propose', **source, action='file', request_id='action-fixture-0001',
                    payload={'upload_id': staged['upload']['upload_id']})
    assert proposal['ok'], proposal
    def artifacts(k, allowed):
        assert call(k, 'draft.status', draft_id=draft['draft_id'], conversation_id=draft['conversation_id'])['ok'] == allowed
        assert call(k, 'messenger.get', action_id=proposal['action']['id'])['ok'] == allowed
        assert call(k, 'messenger.upload_status', **upload)['ok'] == allowed
        assert call(k, 'messenger.events', account_ref=REF)['ok'] == allowed
    artifacts(one, True)
    artifacts(other, False)
    from universal_userio.connector_contract import ConnectorRegistry
    class ProfileConnector:
        def capabilities(self):
            return ['set_profile', 'own_profile']
        def execute(self, request):
            raise AssertionError('profile mutation reached connector')
    service.connector_registry = ConnectorRegistry({(user, REF): [ProfileConnector()]})
    assert not operation(one, 'flags')['flags']['set_profile']
    assert not operation(one, 'set_profile')['ok']
    links.product(one, 'revoke', rid)
    denied(one)
    denied(other)
    artifacts(one, False)
    artifacts(other, False)
