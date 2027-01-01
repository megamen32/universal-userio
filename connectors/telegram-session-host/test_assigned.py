"""Accounts the broker assigned: the real connector between a fake broker, a fake session host and UserIO."""
import json
from pathlib import Path
from types import SimpleNamespace
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import pytest
from assigned_world import NOBODY, World, running
from universal_userio.assigned_accounts import assigned_token


@pytest.fixture
def world(tmp_path, monkeypatch):
    yield from running(tmp_path, monkeypatch)


def assigned(world, key=None):
    """The accounts of the key that are not the owner's own fixture; UserIO lists them by reference."""
    return sorted(a['id'] for a in world.call('accounts.list', key)['accounts'] if a['id'] != 'telegram:1')


def texts(world, account):
    feed = world.read(account, 'account_events', after=0)
    return [e['message']['text'] for e in feed['result']['events']] if feed['ok'] else None


def flags(world, account, key=None):
    return world.call('messenger.account_read', key, account_ref=account.ref, operation='flags')


def comes(world, person, **more):
    """The broker assigns an account; nothing else happens until the connector serves it."""
    ref = f'telegram:{person}'
    account = world.broker.assign(person, **more)
    served = SimpleNamespace(ref=ref, id=account, user='assigned_' + account, host=world.host.accounts[account])
    world.until(lambda: ref in assigned(world))
    return served


def test_accounts_come_and_go_while_running_and_only_the_consumers_key_sees_them(world: World):
    pid = world.child.pid
    assert assigned(world) == [] and assigned(world, world.other) == []
    one = comes(world, 11)
    one.host.incoming('for one')
    world.until(lambda: texts(world, one) == ['for one'])
    # A second one comes while the first works: no restart, and a place of its own.
    two = comes(world, 12)
    two.host.incoming('for two')
    world.until(lambda: texts(world, two) == ['for two'])
    assert texts(world, one) == ['for one'] and world.child.pid == pid
    assert assigned(world) == ['telegram:11', 'telegram:12'] and assigned(world, world.other) == []
    assert {a['id']: a['display_name'] for a in world.call('accounts.list')['accounts']} == {
        'telegram:1': 'Fixture', 'telegram:11': 'Person 11', 'telegram:12': 'Person 12'}
    # Another key has no way to the account, and the connector's door wants its credential.
    assert not flags(world, two, world.other)['ok'] and not flags(world, one, world.other)['ok']
    assert world.until(lambda: flags(world, two).get('flags'))['set_profile'] is False
    wrong = Request(world.origin + f'/assigned/{two.id}/v1/capabilities', headers={'Authorization': 'Bearer x'})
    with pytest.raises(HTTPError) as refused:
        urlopen(wrong, timeout=3)
    assert refused.value.code == 401
    with pytest.raises(HTTPError) as refused:
        urlopen(Request(world.origin + f'/assigned/{NOBODY}/v1/capabilities',
                        headers={'Authorization': 'Bearer ' + assigned_token(world.secret, 'execute', NOBODY)}), timeout=3)
    assert refused.value.code == 404
    right = dict(Authorization='Bearer ' + assigned_token(world.secret, 'execute', two.id))
    with urlopen(Request(world.origin + f'/assigned/{two.id}/v1/capabilities', headers=right), timeout=3) as answer:
        assert 'set_profile' not in json.load(answer)['capabilities']
    # A broken account stops nobody else, and gets well by itself.
    one.host.broken = True
    two.host.incoming('still here')
    world.until(lambda: texts(world, two) == ['for two', 'still here'])
    one.host.broken = False
    one.host.incoming('back again')
    world.until(lambda: texts(world, one) == ['for one', 'back again'])
    # The broker takes the first one back and a third one comes; the key loses the one that went.
    del world.broker.accounts[one.id]
    three = comes(world, 13)
    world.until(lambda: assigned(world) == ['telegram:12', 'telegram:13'])
    world.until(lambda: world.store.accounts(user_id=one.user) == [])
    assert not flags(world, one)['ok']
    three.host.incoming('for three')
    world.until(lambda: texts(world, three) == ['for three'])
    assert world.child.pid == pid and world.child.poll() is None
    assert {'index', two.id, three.id} <= {path.stem for path in Path(world.env['CLAIMS']).glob('*.sqlite')}


def test_an_account_that_cannot_be_anybody_s_yet_waits_alone(world: World):
    pid = world.child.pid
    # Its key is the owner's own account: UserIO refuses it, and its grant goes back at once.
    ref, account = 'telegram:1', world.broker.assign(1)
    taken = SimpleNamespace(ref=ref, id=account, user='assigned_' + account, host=world.host.accounts[account])
    live = comes(world, 22)
    live.host.incoming('for live')
    world.until(lambda: texts(world, live) == ['for live'])
    assert assigned(world) == ['telegram:22']
    world.until(lambda: not taken.host.grants)
    # The owner lets go of it: the account comes by itself under a profile of its own, and nobody
    # restarts anything.
    with world.store._lock, world.store._connection:
        world.store._connection.execute("DELETE FROM provider_accounts WHERE id='telegram:1'")
    world.until(lambda: [a['id'] for a in world.store.accounts(user_id=taken.user)] == [ref], 90)
    assert world.child.pid == pid and world.host.accounts[taken.id] is taken.host
    taken.host.incoming('for the owner no more')
    world.until(lambda: texts(world, taken) == ['for the owner no more'])
