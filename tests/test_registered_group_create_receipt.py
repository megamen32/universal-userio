"""Synthetic registered connector receipts exercise the actual durable consumer."""
import pytest

from universal_userio.connector_contract import ConnectorRegistry
from universal_userio.messenger import Messenger
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT = 'telegram:123'
PAYLOAD = {'title': 'Fixture group', 'participant_ids': ['99', '101']}
PREPARED = {'operation': 'group_create', 'actor_id': '123', 'conversation_kind': 'group',
            'participants': [{'id': '99', 'name': 'First'}, {'id': '101', 'name': 'Second'}]}
REQUEST = 'fixture-group-creation-01'


class Connector:
    def __init__(self, overrides):
        self.overrides = overrides
        self.phases = []

    def capabilities(self):
        return ['group_create']

    def execute(self, request):
        phase = request['input']['phase']
        self.phases.append(phase)
        assert request['account_ref'] == ACCOUNT and request['operation'] == 'group_create'
        result = {'ok': True, 'account_id': ACCOUNT, 'operation': 'group_create'}
        if phase == 'prepare':
            result['resolved'] = PREPARED
        else:
            result.update(status='complete', peer_id='-51', title=PAYLOAD['title'],
                          conversation_kind='group', actor_id='123',
                          participant_ids=['99', '101'], missing_invitees=[],
                          readback_verified=True, receipt='telegram-admin:' + request['request_id'])
            if phase == 'execute':
                assert request['input']['payload']['prepared'] == PREPARED
                result.update(self.overrides)
        return {'version': 1, 'request_id': request['request_id'], 'ok': True,
                'effect': 'accepted', 'result': result}


@pytest.mark.parametrize('overrides', [
    {'status': ['complete']},
    {'status': {'complete': True}},
    {'peer_id': -51},
    {'readback_verified': False},
    {'readback_verified': None},
    {'title': 'Foreign group'},
    {'participant_ids': ['99', '102']},
    {'actor_id': '124'},
    {'missing_invitees': ['99']},
    {'status': 'partial', 'missing_invitees': []},
    {'status': 'partial', 'missing_invitees': ['102']},
    {'status': 'partial', 'missing_invitees': ['99', '99']},
    {'status': 'partial', 'missing_invitees': {'99': True}},
    {'account_id': 'telegram:999'},
    {'receipt': 'telegram-admin:foreign'},
])
def test_unverified_receipt_cannot_accept_group_or_repeat_mutation(tmp_path, monkeypatch, overrides):
    monkeypatch.setenv('USERIO_CORE_READ_VALIDATION', 'python')
    monkeypatch.setenv('USERIO_CONNECTORS_V1', '[]')
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite3')
    try:
        store.register_account(account_id=ACCOUNT, provider='telegram', display_name='Fixture',
                               can_read=True, can_reply=True, credential_ref='relay:fixture')
        service, connector = UserIOService(store, None, None), Connector(overrides)
        service.connector_registry = ConnectorRegistry({(store.owner().user_id, ACCOUNT): [connector]})
        api = Messenger(store, service, store.owner())
        action = api.create_telegram(ACCOUNT, 'group_create', PAYLOAD, REQUEST)
        assert action['status'] == 'sending'
        assert not store.conversations(user_id=store.owner().user_id)
        assert connector.phases == ['prepare', 'execute']
        accepted = api.action_status(action['id'])
        assert accepted['status'] == 'accepted'
        assert accepted['receipt']['peer_id'] == '-51'
        assert api.create_telegram(ACCOUNT, 'group_create', PAYLOAD, REQUEST) == accepted
        assert connector.phases == ['prepare', 'execute', 'status']
    finally:
        store.close()


def fixture_rows():
    import json
    from pathlib import Path
    return json.loads((Path(__file__).resolve().parents[1] /
                       'rust/userio-core/tests/fixtures/group_create_receipt_v1.json').read_text())


@pytest.mark.parametrize('row', fixture_rows(), ids=lambda row: row['id'])
def test_reference_completion_fixture(row):
    from universal_userio.group_create_receipt import verified_completion
    assert verified_completion(**row['input']) is row['valid']


def selected_world(tmp_path, monkeypatch, evaluate, overrides):
    import sys
    from types import SimpleNamespace
    monkeypatch.setenv('USERIO_CORE_READ_VALIDATION', 'rust')
    monkeypatch.setenv('USERIO_CONNECTORS_V1', '[]')
    monkeypatch.setitem(sys.modules, '_userio_core', SimpleNamespace(evaluate=evaluate))
    store = SQLiteUserIOStore(tmp_path / 'selected.sqlite3')
    store.register_account(account_id=ACCOUNT, provider='telegram', display_name='Fixture',
                           can_read=True, can_reply=True, credential_ref='relay:fixture')
    service, connector = UserIOService(store, None, None), Connector(overrides)
    service.connector_registry = ConnectorRegistry({(store.owner().user_id, ACCOUNT): [connector]})
    return store, Messenger(store, service, store.owner()), connector


def exercise_selected(world, *, partial=False):
    store, api, connector = world
    try:
        action = api.create_telegram(ACCOUNT, 'group_create', PAYLOAD, REQUEST)
        if partial:
            assert action['status'] == 'accepted' and action['receipt']['status'] == 'partial'
            assert action['receipt']['result']['missing_invitees'] == ['99']
            assert connector.phases == ['prepare', 'execute']
        else:
            assert action['status'] == 'sending'
            assert action['receipt']['status'] == 'unknown'
            assert not store.conversations(user_id=store.owner().user_id)
            action = api.action_status(action['id'])
            assert action['status'] == 'accepted' and action['receipt']['status'] == 'complete'
            assert connector.phases == ['prepare', 'execute', 'status']
        assert api.create_telegram(ACCOUNT, 'group_create', PAYLOAD, REQUEST) == action
        assert [row['peer_id'] for row in store.conversations(user_id=store.owner().user_id)] == ['-51']
    finally:
        store.close()


@pytest.mark.parametrize('failure', ['wrong-id', 'malformed', 'exception'])
def test_selected_core_failure_cannot_accept_or_retry_write(tmp_path, monkeypatch, failure):
    import json
    from universal_userio.group_create_receipt import verified_completion
    seen = []
    def evaluate(raw):
        request = json.loads(raw)
        assert request['operation'] == 'group_create.validate_completion'
        seen.append(request['input'])
        if len(seen) == 1:
            if failure == 'exception':
                raise RuntimeError('synthetic failure')
            if failure == 'wrong-id':
                request['request_id'] = 'foreign'
            if failure == 'malformed':
                return json.dumps({'version':1, 'request_id':request['request_id'], 'ok':True,
                                   'result':{'valid':1}}).encode()
        return json.dumps({'version':1, 'request_id':request['request_id'], 'ok':True,
                           'result':{'valid':verified_completion(**request['input'])}}).encode()
    exercise_selected(selected_world(tmp_path, monkeypatch, evaluate, {}))
    assert len(seen) == 2


def test_actual_native_group_receipt_when_explicit_gate(tmp_path, monkeypatch):
    import os
    from universal_userio.group_create_receipt import verified_completion
    if os.environ.get('USERIO_TEST_NATIVE_CORE') != '1':
        pytest.skip('native extension build gate not requested')
    import _userio_core
    for row in fixture_rows():
        assert verified_completion(**row['input'], evaluator=_userio_core.evaluate) is row['valid']
    exercise_selected(selected_world(tmp_path, monkeypatch, _userio_core.evaluate, {'readback_verified':False}))


def test_selected_partial_preserves_missing_member_semantics(tmp_path, monkeypatch):
    import json
    from universal_userio.group_create_receipt import verified_completion
    seen = []
    def evaluate(raw):
        request = json.loads(raw)
        assert request['operation'] == 'group_create.validate_completion'
        seen.append(request['input'])
        return json.dumps({'version':1, 'request_id':request['request_id'], 'ok':True,
                           'result':{'valid':verified_completion(**request['input'])}}).encode()
    exercise_selected(selected_world(tmp_path, monkeypatch, evaluate,
                                      {'status':'partial', 'missing_invitees':['99'], 'participant_ids':['101','99']}),
                      partial=True)
    assert len(seen) == 1
