import pytest
from universal_userio.store import SQLiteUserIOStore
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.account_links import Links, Denied, inbound, linked_principal

HOST = '00000000-0000-4000-8000-000000000002'


@pytest.fixture
def setup(tmp_path, monkeypatch):
    monkeypatch.setenv('USERIO_LINK_SECRET', 'synthetic')
    store = SQLiteUserIOStore(tmp_path / 'fixture.sqlite')
    user, _ = store.create_user('fixture', 'synthetic fixture password')
    store.register_account(user_id=user.user_id, account_id='telegram:1', provider='telegram',
                           display_name='Fixture', can_read=True, can_reply=True, credential_ref='fixture')
    def key():
        row = PersonalTokens(store).create(user.user_id, 'Fixture', scope='messenger_actions', account_refs=['telegram:1'])
        return store.authenticate_token(row['token'])
    one, two = key(), key()
    start = dict(product_id='opaque', idempotency_key='first', return_url='https://example.invalid/back')
    events = []
    links = Links(store, {one.token_id: dict(name='Product', returns=[start['return_url']])},
                  'https://example.invalid', lambda op, rid, host: events.append((op, host)) or 'revoked')
    return links, one, two, start, events


def test_start_recovery_claim_expiry_cancel(setup):
    links, one, two, start, _ = setup
    with pytest.raises(Denied): links.product(two, 'start', start)
    with pytest.raises(Denied): links.product(one, 'start', dict(start, return_url=start['return_url']+'/'))
    first = links.product(one, 'start', start)
    assert first == links.product(one, 'start', start) == links.product(one, 'read', {'idempotency_key':'first'})
    rid = dict(request_id=first['request_id'])
    claim = dict(ticket=first['link'].split('#')[1], browser='a'*64)
    assert links.browser('claim', claim)['name'] == 'Product'
    with pytest.raises(Denied): links.browser('claim', claim)
    with pytest.raises(Denied): links.browser('consent', dict(**rid, browser='b'*64))
    assert 'link' not in links.product(one, 'read', rid)
    assert links.product(one, 'cancel', rid)['state'] == 'cancelled'
    links.product(one, 'start', dict(start, idempotency_key='next'))
    links.store._connection.execute('UPDATE account_links SET expires=0')
    assert links.product(one, 'read', {'idempotency_key':'next'})['state'] == 'expired'


@pytest.mark.parametrize('end', ['person','product','phone','duplicate'])
def test_consent_grant_and_removal(setup, end):
    links, one, two, start, events = setup
    first = links.product(one, 'start', start)
    rid = dict(request_id=first['request_id'])
    browser = dict(**rid, browser='a'*64)
    links.browser('claim', dict(ticket=first['link'].split('#')[1], browser=browser['browser']))
    ref = 'telegram:1' if end == 'duplicate' else 'telegram:2'
    result = dict(**rid, account_ref=ref, display_name='Fixture', premium=True, host_account=HOST)
    assert not links.serve('links', dict(holding=[]))['open']
    with pytest.raises(Denied): links.serve('finish', result)
    links.browser('consent', browser)
    assert links.serve('links', dict(holding=[]))['open'] == [dict(**rid, state='awaiting_person')]
    with pytest.raises(Denied): links.browser('finish', dict(browser, **result))
    done = links.serve('finish', result)
    if end == 'duplicate':
        assert done['reason'] == 'account_in_use'
        assert links.store.accounts(user_id=one.user_id)[0]['credential_ref'] == 'fixture'
        # The login service still holds this authorization, until the connector has logged it out.
        assert links.serve('links', dict(holding=[]))['open'] == [dict(**rid, state='failed')]
        links.serve('settled', rid)
        assert not links.serve('links', dict(holding=[]))['open']
        return
    assert links.serve('finish', result) == done
    seen = links.serve('links', dict(holding=[rid['request_id']]))
    served = seen['connected'][0]
    assert (served['account_ref'], served['host_account'], seen['open'], seen['gone']) == (ref, HOST, [], [])
    assert served['inbound_token'] != served['connector_token']
    entry = [dict(user_id='link_' + rid['request_id'], account_ref=ref)]
    assert inbound(links.store, 'Bearer ' + served['inbound_token']) == entry
    assert inbound(links.store, 'Bearer ' + served['connector_token']) == []
    assert done['return_url'] == start['return_url']+'?request_id='+rid['request_id']
    args = {'account_ref':ref}
    assert linked_principal(links.store, two, 'history', args) == two
    grant = linked_principal(links.store, one, 'history', args)
    assert grant.user_id != one.user_id and grant.messenger_accounts == (ref,)
    assert links.product(one, 'read', rid)['premium']
    if end == 'person': links.browser('revoke', browser)
    elif end == 'product': links.product(one, 'revoke', rid)
    else: links.serve('session-ended', dict(**rid, host_account=HOST))
    assert links.product(one, 'read', rid)['state'] == 'disconnected'
    assert linked_principal(links.store, one, 'history', args) == one
    assert (('logout', HOST) in events) == (end != 'phone')
    seen = links.serve('links', dict(holding=[rid['request_id'], 'f' * 32]))
    assert seen == dict(connected=[], open=[], leaving=[], gone=[rid])
    assert inbound(links.store, 'Bearer ' + served['inbound_token']) == []


def test_messenger_reply_is_bound_to_grant(setup):
    from universal_userio.contracts import InboxMessage
    from universal_userio.mcp_dispatch import UserIOToolDispatcher
    from universal_userio.service import UserIOService

    class Connector:
        calls = []

        def capabilities(self):
            return ['reply']

        def execute(self, request):
            self.calls.append(request['account_ref'])
            return dict(version=1, request_id=request['request_id'], ok=True, effect='accepted',
                        result=dict(account_ref=request['account_ref'], peer_id='3',
                                    provider_message_id='78', receipt='fixture'))

    links, one, two, start, _ = setup
    first = links.product(one,'start',start)
    browser = dict(request_id=first['request_id'],browser='a'*64)
    links.browser('claim',dict(ticket=first['link'].split('#')[1],browser=browser['browser']))
    links.browser('consent',browser)
    ref = 'telegram:2'
    links.serve('finish',dict(browser, account_ref=ref, display_name='Fixture', host_account=HOST))
    store = links.store
    service = UserIOService(store,object(),object())
    linked = service.connector_registry.linked
    service.connector_registry.linked = lambda *key: linked(*key) and Connector()
    user = store.ingress_user(source='telegram',account_id=ref)
    message = InboxMessage(source='telegram',message_id=ref+'|3:77',sender='3',body='original',
                           received_at=100,direction='incoming',peer_id='3',conversation_kind='direct')
    chat,_ = service.receive(message,route_id='telegram',account_ref=ref,user_id=user)
    api = UserIOToolDispatcher(store,service)
    def call(key,op,**args):
        return api.dispatch('userio.messenger.'+op,args,principal=key)
    assert not call(two,'history',account_ref=ref,conversation_id=chat)['ok']
    assert call(one,'history',account_ref=ref,conversation_id=chat,refresh=False)['ok']
    action = call(one,'propose',account_ref=ref,conversation_id=chat,source_message_id=message.message_id,
                  action='reply',payload={'text':'answer'},request_id='synthetic-reply-0001')['action']
    approval = dict(action_id=action['id'],expected_hash=action['hash'],confirm=True)
    assert not call(two,'approve',**approval)['ok']
    assert call(one,'approve',**approval)['ok']
    assert Connector.calls==[ref]
    links.product(one,'revoke',{'request_id':first['request_id']})
    assert not call(one,'history',account_ref=ref,conversation_id=chat)['ok']


def test_browser_status_retries_pending_logout_until_revoked(setup):
    links, one, _, start, _ = setup
    first = links.product(one, 'start', start)
    browser = dict(request_id=first['request_id'], browser='a'*64)
    links.browser('claim', dict(ticket=first['link'].split('#')[1], browser=browser['browser']))
    links.browser('consent', browser)
    links.serve('finish', dict(browser, account_ref='telegram:2', display_name='Fixture', host_account=HOST))
    outcomes = iter(['pending', 'revoked'])

    def logout(op, rid, host):
        assert (op, rid, host) == ('logout', first['request_id'], HOST)
        return next(outcomes)

    links.connector = logout
    assert links.browser('revoke', browser)['reason'] == 'logout_pending'
    result = links.browser('status', browser)
    assert result['reason'] == 'revoked'
    assert result['state'] == 'disconnected'
    assert links.browser('status', browser) == result


def test_offline_probe_preserves_grant_until_definite_end(setup):
    links, one, _, start, _ = setup
    first = links.product(one, 'start', start)
    rid = dict(request_id=first['request_id'])
    browser = dict(**rid, browser='a'*64)
    links.browser('claim', dict(ticket=first['link'].split('#')[1], browser=browser['browser']))
    links.browser('consent', browser)
    links.serve('finish', dict(browser, account_ref='telegram:2', display_name='Fixture', host_account=HOST))
    def offline(*args):
        raise OSError('private diagnostic')
    links.connector = offline
    view = links.product(one, 'read', rid)
    assert view['state'] == 'connected' and view['confirmed'] is False
    assert 'private' not in str(view)
    links.connector = lambda *_: 'active'
    assert links.product(one, 'read', rid)['confirmed'] is True
    links.connector = lambda *_: 'ended'
    assert links.product(one, 'read', rid)['reason'] == 'session_ended'


def test_consent_names_product_ai_and_first_contacts():
    from pathlib import Path
    page = (Path(__file__).parents[1] / 'connectors/telegram-session-host/src/account-link.html').read_text()
    for term in ('v.name', 'искусственный интеллект', 'любые чаты', 'от вашего имени',
                 'незнакомым людям', 'лимитов', 'профили', 'группы', 'Отозвать доступ', 'завершить сеанс'):
        assert term in page


def test_a_link_without_settings_is_unavailable_not_someone_elses(setup, monkeypatch):
    from universal_userio.connector_contract import ConnectorError
    from universal_userio.service import UserIOService

    links, one, _, start, _ = setup
    first = links.product(one, 'start', start)
    browser = dict(request_id=first['request_id'], browser='a'*64)
    links.browser('claim', dict(ticket=first['link'].split('#')[1], browser=browser['browser']))
    links.browser('consent', browser)
    links.serve('finish', dict(browser, account_ref='telegram:2', display_name='Fixture', host_account=HOST))
    registry = UserIOService(links.store, object(), object()).connector_registry
    user = 'link_' + first['request_id']
    assert registry.has_account(user, 'telegram:2')
    assert not registry.has_account(user, 'telegram:1') and not registry.has_account(one.user_id, 'telegram:2')
    with pytest.raises(ConnectorError, match='unavailable'):
        registry.advertised(user, 'telegram:2')
    monkeypatch.setenv('USERIO_LINK_CONNECTOR_URL', 'http://connector.invalid/')
    assert registry.connectors(user, 'telegram:2')[0].base_url.endswith('/links/' + first['request_id'])
