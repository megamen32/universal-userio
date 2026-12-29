import json
import pytest
from universal_userio.store import SQLiteUserIOStore
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.account_links import Links, Denied, linked_principal


@pytest.fixture
def setup(tmp_path):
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
                  'https://example.invalid', lambda op, rid: events.append(op) or 'revoked')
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
    result = dict(**browser, account_ref=ref, display_name='Fixture', premium=True, slot='account-2')
    with pytest.raises(Denied): links.browser('finish', result)
    links.browser('consent', browser)
    done = links.browser('finish', result)
    if end == 'duplicate':
        assert done['reason'] == 'account_in_use'
        assert links.store.accounts(user_id=one.user_id)[0]['credential_ref'] == 'fixture'
        return
    assert done['return_url'] == start['return_url']+'?request_id='+rid['request_id']
    args = {'account_ref':ref}
    assert linked_principal(links.store, two, 'history', args) == two
    grant = linked_principal(links.store, one, 'history', args)
    assert grant.user_id != one.user_id and grant.messenger_accounts == (ref,)
    assert links.product(one, 'read', rid)['premium']
    if end == 'person': links.browser('revoke', browser)
    elif end == 'product': links.product(one, 'revoke', rid)
    else: links.browser('ended', browser)
    assert links.product(one, 'read', rid)['state'] == 'disconnected'
    assert linked_principal(links.store, one, 'history', args) == one
    assert ('logout' in events) == (end != 'phone')
