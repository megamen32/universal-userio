import json

import pytest
from universal_userio.account_links import Denied, linked_principal, scoped_accounts
from universal_userio.assigned_accounts import Assigned, connector, inbound
from universal_userio.connector_contract import ConnectorError, HttpConnector
from universal_userio.personal_tokens import PersonalTokens
from universal_userio.store import SQLiteUserIOStore

HOST = '00000000-0000-4000-8000-000000000001'
OTHER = '00000000-0000-4000-8000-000000000002'
REF = 'telegram:2'
PROFILE = 'assigned_' + HOST


@pytest.fixture
def setup(tmp_path, monkeypatch):
    monkeypatch.setenv('USERIO_ASSIGNED_SECRET', 'synthetic')
    monkeypatch.setenv('USERIO_ASSIGNED_CONNECTOR_URL', 'http://127.0.0.1:18114')
    store = SQLiteUserIOStore(tmp_path / 'fixture.sqlite')
    user, _ = store.create_user('fixture', 'synthetic fixture password')
    store.register_account(user_id=user.user_id, account_id='telegram:1', provider='telegram',
                           display_name='Fixture', can_read=True, can_reply=True, credential_ref='fixture')
    def key(name):
        grants = [dict(account_ref='telegram:1', access='read_only', chats=None)]
        row = PersonalTokens(store).create(user.user_id, name, scope='scoped_messenger', grants=grants)
        return store.authenticate_token(row['token'])
    consumer, other = key('Autogram'), key('Other')
    monkeypatch.setenv('USERIO_ASSIGNED_KEYS', json.dumps({consumer.token_id: dict(consumer='autogram')}))
    return Assigned(store), consumer, other


def body(*serving, consumer='autogram', gone=()):
    return dict(consumer=consumer, serving=list(serving), gone=list(gone))


def serving(host=HOST, ref=REF, **more):
    return dict(host_account=host, account_ref=ref, display_name='Ann') | more


def listed(store, principal):
    return [a['id'] for a in scoped_accounts(store, principal)['accounts']]


def test_an_assigned_account_belongs_to_the_consumers_key_alone(setup):
    assigned, consumer, other = setup
    store = assigned.store
    assert assigned.serve(body()) == dict(served=[], refused=[], known=[])
    answer = assigned.serve(body(serving()))
    served = answer['served'][0]
    assert (served['host_account'], served['account_ref'], answer['refused'], answer['known']) == (HOST, REF, [], [HOST])
    assert served['connector_token'] != served['inbound_token']
    assert assigned.serve(body(serving()))['served'] == [served]
    entry = [dict(user_id=PROFILE, account_ref=REF)]
    assert inbound(store, 'Bearer ' + served['inbound_token']) == entry
    assert inbound(store, 'Bearer ' + served['connector_token']) == []
    args = dict(account_ref=REF)
    grant = linked_principal(store, consumer, 'history', args)
    assert (grant.user_id, grant.username, grant.messenger_accounts) == (PROFILE, PROFILE, (REF,))
    assert grant.messenger_grants == (dict(account_ref=REF, access='read_write', chats=None, linked=True),)
    assert linked_principal(store, other, 'history', args) == other
    assert listed(store, consumer) == ['telegram:1', REF] and listed(store, other) == ['telegram:1']
    assert store.accounts(user_id=PROFILE)[0]['display_name'] == 'Ann'
    found = connector(store, PROFILE, REF)
    assert isinstance(found, HttpConnector) and found.base_url == 'http://127.0.0.1:18114/assigned/' + HOST
    assert connector(store, PROFILE, 'telegram:1') is None
    # Another consumer's word takes nothing away from ours.
    assert assigned.serve(body(consumer='tgc', gone=[HOST]))['known'] == []
    assert inbound(store, 'Bearer ' + served['inbound_token']) == entry
    # The broker takes the account back: the key loses it, whoever else is named.
    unknown = '00000000-0000-4000-8000-000000000009'
    assert assigned.serve(body(gone=[HOST, unknown])) == dict(served=[], refused=[], known=[])
    assert inbound(store, 'Bearer ' + served['inbound_token']) == []
    assert linked_principal(store, consumer, 'history', args) == consumer
    assert listed(store, consumer) == ['telegram:1']
    # It comes back later under the same name.
    assert assigned.serve(body(serving()))['served'] == [served]


def test_an_account_that_is_somebody_elses_is_refused_and_left_alone(setup):
    assigned, consumer, other = setup
    store = assigned.store
    # The owner's own account, and a person's link to another one.
    store.register_account(user_id=consumer.user_id, account_id='telegram:3', provider='telegram',
                           display_name='Link', can_read=True, can_reply=True,
                           credential_ref='session-host:' + OTHER)
    assert assigned.serve(body(serving(account_ref='telegram:1')))['refused'] == [HOST]
    assert assigned.serve(body(serving(host=OTHER, account_ref='telegram:3')))['refused'] == [OTHER]
    assert not assigned.serve(body(serving(account_ref='telegram:1')))['known']
    assert store.accounts(user_id=PROFILE) == []
    # The same account asked for by another consumer stays ours.
    assert assigned.serve(body(serving()))['served']
    refused = assigned.serve(body(serving(), consumer='tgc'))
    assert refused['refused'] == [HOST] and refused['known'] == []
    assert [a['id'] for a in store.accounts(user_id=PROFILE)] == [REF]


def test_a_key_taken_out_of_the_settings_sees_the_accounts_no_more(setup, monkeypatch):
    assigned, consumer, other = setup
    store = assigned.store
    served = assigned.serve(body(serving()))['served'][0]
    monkeypatch.setenv('USERIO_ASSIGNED_KEYS', '{}')
    assert listed(store, consumer) == ['telegram:1']
    assert linked_principal(store, consumer, 'history', dict(account_ref=REF)) == consumer
    monkeypatch.delenv('USERIO_ASSIGNED_CONNECTOR_URL')
    with pytest.raises(ConnectorError):
        connector(store, PROFILE, REF).capabilities()
    monkeypatch.delenv('USERIO_ASSIGNED_SECRET')
    assert inbound(store, 'Bearer ' + served['inbound_token']) == []
    assert inbound(store, 'Bearer x') == []


def test_malformed_names_are_refused(setup):
    assigned, consumer, other = setup
    for bad in (serving(host='../x'), serving(account_ref='telegram:0'), serving(account_ref='vk:1'),
                serving(display_name=''), serving(account_ref=REF, display_name=7)):
        with pytest.raises(Denied):
            assigned.serve(body(bad))
    with pytest.raises(Denied):
        assigned.serve(body(serving(), consumer=''))
    assert assigned.store._connection.execute('SELECT count(*) FROM assigned_accounts').fetchone()[0] == 0
