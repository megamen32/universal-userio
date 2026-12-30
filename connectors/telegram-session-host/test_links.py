"""People's own accounts through the real connector, a fake login service and a fake session host."""
import json
import time
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import pytest
from link_world import RETURN, World, running
from universal_userio.mcp_surface import UserIOMcpSurface

KEY = 'a' * 32


@pytest.fixture
def world(tmp_path, monkeypatch, request):
    yield from running(tmp_path, monkeypatch, getattr(request, 'param', 'scoped_messenger'))


def login(world: World):
    """The whole way of a person: claim, consent, scan, a wrong and a right password."""
    first = world.start()
    rid, ticket = dict(request_id=first['request_id']), dict(ticket=first['link'].split('#')[1])
    assert '/account-link/#' in first['link']
    view, cookie = world.post('claim', ticket)
    assert not view['consent'] and not world.logins.calls
    assert world.refused('claim', ticket) == world.refused('consent', rid) == 403
    assert not world.logins.calls
    world.post('consent', rid, cookie)
    state = world.logins.logins[rid['request_id']]
    status = lambda: world.post('status', rid, cookie)[0]
    assert 'image' not in status() and not status()['password_needed']
    state.update(state='waiting_scan', qr='tg://login?token=c3ludGhldGlj', qr_expires_at='2099-01-01T00:00:00Z')
    assert status()['image'].startswith('data:image/svg+xml;base64,')
    state.pop('qr')
    state.update(state='password_needed', hint=None, person=2)
    assert status()['password_needed'] and not status()['retry'] and 'image' not in status()
    wrong, _ = world.post('password', dict(rid, password='fixture-wrong'), cookie)
    assert wrong['retry'] and wrong['password_needed']
    done, _ = world.post('password', dict(rid, password='fixture-correct'), cookie)
    assert done['state'] == 'connected' and done['return_url'] == RETURN + '?request_id=' + rid['request_id']
    seen = world.product('read', rid)
    assert (seen['account_ref'], seen['display_name'], seen['premium'], seen['confirmed']) == (
        'telegram:2', 'Person 2', True, True)
    assert set(seen) == {'request_id', 'state', 'account_ref', 'display_name', 'premium', 'confirmed'}
    return rid, cookie


@pytest.mark.parametrize('world', ['scoped_messenger', 'messenger_actions'], indirect=True)
@pytest.mark.parametrize('person', [True, False])
def test_consent_scan_password_return_and_revoke(world, person):
    rid, cookie = login(world)
    assert world.logins.calls.count('start') == 1
    gone = world.post('revoke', rid, cookie)[0] if person else world.product('revoke', rid)
    assert (gone['state'], gone['reason']) == ('disconnected', 'revoked')
    assert world.product('read', rid)['reason'] == 'revoked'
    assert world.logins.calls.count('logout') and not world.host.accounts


def test_the_page_answers_only_its_own_browser(world):
    with urlopen(world.origin + '/account-link/', timeout=3) as page:
        policy = page.headers['Content-Security-Policy']
        nonce = policy.split("script-src 'nonce-")[1].split("'")[0]
        assert page.read().decode().count(f'nonce="{nonce}"') == 2
        assert "default-src 'none'" in policy and "frame-ancestors 'none'" in policy
        assert page.headers['Cache-Control'] == 'no-store' and page.headers['Referrer-Policy'] == 'no-referrer'
    rid, cookie, _ = world.open()
    assert cookie.startswith('__Host-link-' + rid['request_id'])
    assert world.refused('status', rid, cookie) is None
    assert world.refused('status', rid, cookie, Origin='https://example.invalid') == 403
    assert world.refused('status', rid, cookie, **{'Content-Type': 'text/plain'}) == 403
    assert world.refused('status', rid, cookie + '0') == 403
    assert world.refused('finish', rid, cookie) == 403
    # The inner doors want the shared secret or the token of the link.
    for path in ('probe', 'logout', 'v1/execute'):
        request = Request(f"{world.origin}/links/{rid['request_id']}/{path}", b'{}', {'Authorization': 'Bearer x'})
        with pytest.raises(HTTPError) as refused:
            urlopen(request, timeout=3)
        assert refused.value.code in (401, 404)
    world.logins.down = True
    assert world.refused('status', rid, cookie) == 503


def test_a_product_writes_first_to_a_stranger_from_the_linked_account(world):
    rid, _ = login(world)
    link = type('Link', (), dict(ref='telegram:2', host=next(iter(world.host.accounts.values()))))
    surface = UserIOMcpSurface(world.store, world.service)
    principal = world.store.authenticate_token(world.key['token'])
    listed = lambda key: [a['id'] for a in world.call('accounts.list', key)['accounts']]
    assert listed(world.key) == ['telegram:1', link.ref] and listed(world.other) == ['telegram:1']
    manifest = {tool['name'] for tool in surface.tool_manifest(principal=principal)['tools']}
    assert {'userio.messages.prepare', 'userio.messages.send', 'userio.messenger.account_write'} <= manifest
    flags = world.until(lambda: world.read(link, 'flags').get('flags'))
    assert flags == dict.fromkeys(flags, True) | dict(
        set_profile=False, formatting=False, media_send=False, own_showcase=False, set_showcase=False)
    contact = dict(account_ref=link.ref, identifier='stranger')
    prepare = dict(contact, text='Hello', request_id=KEY)
    assert not world.call('contacts.resolve', world.other, **contact)['ok']
    assert not world.call('messages.prepare', world.other, **prepare)['ok']
    assert not world.call('contacts.resolve', account_ref=link.ref, identifier='nobody')['ok']
    draft = world.call('messages.prepare', **prepare)
    assert draft['ok'] and not link.host.sent
    approval = dict(draft_id=draft['draft_id'], confirm=True, expected_text='Hello',
                    expected_chat_id=draft['conversation_id'], expected_attachments=[])
    assert not world.call('messages.send', world.other, **approval)['ok'] and not link.host.sent
    sent = world.call('messages.send', **approval)
    assert sent['delivery_confirmed'] and link.host.sent == [(777, 'Hello')]
    known = world.read(link, 'reconcile', peer_ref='777', request_id=KEY)
    assert known['result']['message_ref'] == '501'
    write = dict(account_ref=link.ref, operation='set_profile', confirm=True, request_id=KEY, display_name='No')
    assert not world.call('messenger.account_write', **write)['ok']
    assert world.read(link, 'search_groups', query='Public')['result']['groups'][0]['peer_ref'] == '-1000000000022'
    status = dict(draft_id=draft['draft_id'], conversation_id=draft['conversation_id'])
    assert world.call('draft.status', **status)['ok'] and not world.call('draft.status', world.other, **status)['ok']
    chat = world.read(link, 'conversation', peer_ref='777')
    assert chat['result']['conversation_id'] == draft['conversation_id']
    world.product('revoke', rid)
    assert listed(world.key) == ['telegram:1'] and not world.call('draft.status', **status)['ok']
    assert not world.call('contacts.resolve', **contact)['ok'] and not world.read(link, 'flags')['ok']


def texts(world, link):
    feed = world.read(link, 'account_events', after=0)
    return [e['message']['text'] for e in feed['result']['events']] if feed['ok'] else None


def stored(world, link):
    rows = world.store._connection.execute('SELECT body FROM messages WHERE user_id=?', (link.user,))
    return [row['body'] for row in rows]


def test_a_broken_account_stops_nobody_else(world):
    pid = world.child.pid
    one, two = world.connect('one', 11), world.connect('two', 12)
    one.host.incoming('for one')
    two.host.incoming('for two')
    world.until(lambda: stored(world, one) == ['for one'] and stored(world, two) == ['for two'])
    assert texts(world, one) == ['for one'] and texts(world, two) == ['for two']
    one.host.broken = True
    two.host.incoming('still here')
    world.until(lambda: stored(world, two) == ['for two', 'still here'])
    started = time.monotonic()
    assert texts(world, two) == ['for two', 'still here'] and time.monotonic() - started < 3
    # Trouble at the host is no news about the authorization.
    assert world.product('read', one.rid)['state'] == 'connected'
    one.host.broken = False
    one.host.incoming('back again')
    world.until(lambda: stored(world, one) == ['for one', 'back again'], 40)
    # A third one comes and the first one goes while the second one works.
    three = world.connect('three', 13)
    assert world.product('revoke', one.rid)['reason'] == 'revoked'
    three.host.incoming('for three')
    world.until(lambda: stored(world, three) == ['for three'])
    two.host.incoming('last')
    world.until(lambda: stored(world, two)[-1] == 'last')
    files = lambda: {path.stem for path in (world.child_dir()).glob('*.sqlite')}
    world.until(lambda: files() == {two.rid['request_id'], three.rid['request_id']})
    assert world.child.pid == pid and world.child.poll() is None


def test_events_reach_only_their_own_link(world):
    one, two = world.connect('one', 11), world.connect('two', 12)
    world.until(lambda: two.host.grants)
    from universal_userio.account_links import link_token
    def bring(credential, account, purpose='inbound'):
        event = dict(event_type='message_read', cursor='1', peer_id=42, max_id=8, inbox=False)
        token = link_token(world.secret, purpose, credential.rid['request_id'])
        request = Request(world.userio + '/v1/messages', json.dumps(
            dict(account_id=account, route_id='telegram', event=event)).encode(), {'Authorization': 'Bearer ' + token})
        try:
            return urlopen(request, timeout=5).status
        except HTTPError as error:
            return error.code
    assert bring(one, one.ref) == bring(two, two.ref) == 202
    assert bring(one, two.ref) == bring(one, 'telegram:1') == 403
    assert bring(one, one.ref, 'execute') != 202
    # The same holds the other way round: the token of one link does not open another.
    foreign = Request(f"{world.origin}/links/{two.rid['request_id']}/v1/capabilities",
                      headers={'Authorization': 'Bearer ' + link_token(world.secret, 'execute', one.rid['request_id'])})
    with pytest.raises(HTTPError) as refused:
        urlopen(foreign, timeout=5)
    assert refused.value.code == 401
    world.product('revoke', one.rid)
    assert bring(one, one.ref) != 202


def test_a_restart_keeps_links_cursors_and_claims(world):
    link = world.connect('one', 11)
    link.host.incoming('before')
    world.until(lambda: stored(world, link) == ['before'])
    draft = world.call('messages.prepare', account_ref=link.ref, identifier='stranger', text='Hi', request_id=KEY)
    approval = dict(draft_id=draft['draft_id'], confirm=True, expected_text='Hi',
                    expected_chat_id=draft['conversation_id'], expected_attachments=[])
    assert world.call('messages.send', **approval)['delivery_confirmed']
    # Another person is in the middle of a login, and finishes while nobody listens.
    rid, cookie, state = world.open('two')
    world.stop()
    assert world.product('read', link.rid)['confirmed'] is False
    world.logins.connect(state, 12)
    link.host.incoming('meanwhile')
    world.launch()
    world.until(lambda: stored(world, link) == ['before', 'meanwhile'])
    assert texts(world, link) == ['before', 'meanwhile']
    assert world.read(link, 'reconcile', peer_ref='777', request_id=KEY)['result']['message_ref'] == '501'
    assert link.host.sent == [(777, 'Hi')]
    world.until(lambda: world.product('read', rid)['state'] == 'connected')
    assert world.post('status', rid, cookie)[0]['state'] == 'connected'


@pytest.mark.parametrize('end', ['cancelled', 'expired'])
def test_a_person_who_signs_in_too_late_is_logged_out(world, end):
    rid, _, state = world.open()
    world.logins.down = True
    if end == 'cancelled':
        world.product('cancel', rid)
    else:
        with world.store._lock, world.store._connection as db:
            db.execute('UPDATE account_links SET expires=0')
    world.logins.connect(state, 11)
    world.logins.down = False
    world.until(lambda: 'logout' in world.logins.calls)
    assert world.product('read', rid)['state'] == end and not world.host.accounts
    row = lambda: world.store._connection.execute('SELECT login FROM account_links').fetchone()[0]
    world.until(lambda: row() == 0)
    # An abandoned login is cancelled as well.
    rid, _, state = world.open('next')
    world.product('cancel', rid)
    world.until(lambda: state['state'] == 'cancelled')


@pytest.mark.parametrize('reason,told', [('account_in_use', 'account_in_use'), ('no_route', 'login_failed')])
def test_a_failed_login_is_told(world, reason, told):
    rid, cookie, state = world.open()
    state.update(state='failed', reason=reason)
    world.until(lambda: world.product('read', rid)['state'] == 'failed')
    assert world.product('read', rid)['reason'] == told
    assert world.post('status', rid, cookie)[0]['reason'] == told


def test_an_account_known_to_userio_is_not_connected_twice(world):
    rid, cookie, state = world.open()
    world.logins.connect(state, 1)
    world.until(lambda: world.product('read', rid)['state'] == 'failed')
    assert world.product('read', rid)['reason'] == 'account_in_use'
    world.until(lambda: 'logout' in world.logins.calls)


def test_unknown_is_never_an_end_and_a_logout_is_repeated(world):
    link = world.connect('one', 11)
    assert world.product('read', link.rid)['confirmed'] is True
    world.logins.accounts[link.uuid] = 'unknown'
    assert world.product('read', link.rid) | dict(confirmed=False) == world.product('read', link.rid)
    world.logins.down = True
    assert world.product('read', link.rid)['confirmed'] is False
    world.logins.down, world.logins.hold_logout = False, True
    assert world.product('revoke', link.rid)['reason'] == 'logout_pending'
    world.logins.hold_logout = False
    # Nobody asks; the connector still sees it through.
    row = lambda: world.store._connection.execute('SELECT reason FROM account_links').fetchone()[0]
    world.until(lambda: row() == 'revoked')
    again = world.connect('two', 11)
    world.until(lambda: again.host.grants)
    world.logins.accounts[again.uuid] = 'ended'
    assert world.product('read', again.rid)['reason'] == 'session_ended'
    world.until(lambda: any(call.startswith(f'grants/{again.uuid}') for call in world.host.calls))


def test_a_session_ended_in_telegram_is_noticed_without_a_reader(world):
    link = world.connect('one', 11)
    world.until(lambda: link.host.grants)
    link.host.broken = True
    world.logins.accounts[link.uuid] = 'unknown'
    row = lambda: world.store._connection.execute('SELECT state,reason FROM account_links').fetchone()
    time.sleep(33)  # The connector asks twice a minute; an unknown state changes nothing.
    assert row()['state'] == 'connected'
    world.logins.accounts[link.uuid] = 'ended'
    world.until(lambda: tuple(row()) == ('disconnected', 'session_ended'), 40)
