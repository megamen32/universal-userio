"""Lost-ACK membership proofs through the real Messenger/QR provider facade."""
import pytest

from universal_userio.messenger import Messenger
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

ACCOUNT = 'telegram:123'
MEMBER = '99'


class MemberOutbox:
    def __init__(self, overrides):
        self.overrides = overrides
        self.writes = []
        self.reads = []
        self.proof = None

    def telegram_admin_prepare(self, *, account_ref, operation, payload):
        assert account_ref == ACCOUNT
        prepared = {'operation': operation, 'actor_id': '123', 'peer_id': payload['peer_id'],
                    'conversation_kind': payload['conversation_kind'],
                    'participant': {'id': payload['participant_id'], 'name': 'Fixture member'}}
        if operation == 'group_remove' and payload['conversation_kind'] == 'channel':
            assert payload['ban_on_supergroup'] is True
            prepared['effect'] = 'ban'
        return {'ok': True, 'account_id': account_ref, 'operation': operation, 'resolved': prepared}

    def telegram_admin_execute(self, *, account_ref, operation, payload, request_id):
        assert not self.writes, 'uncertain approval must never submit a second mutation'
        self.writes.append(request_id)
        prepared = payload['prepared']
        self.proof = {'ok': True, 'account_id': account_ref, 'operation': operation,
                      'status': 'complete', 'peer_id': prepared['peer_id'],
                      'conversation_kind': prepared['conversation_kind'],
                      'participant_id': prepared['participant']['id'],
                      'receipt': 'telegram-admin:' + request_id, 'readback_verified': True}
        if 'effect' in prepared:
            self.proof['effect'] = prepared['effect']
        raise TimeoutError('synthetic lost acknowledgement')

    def telegram_admin_status(self, *, account_ref, request_id):
        self.reads.append((account_ref, request_id))
        assert request_id == self.writes[0]
        return {**self.proof, **(self.overrides if len(self.reads) == 1 else {})}


def world(tmp_path, monkeypatch, operation, kind, overrides, *, evaluator=None):
    import sys
    from types import SimpleNamespace
    monkeypatch.setenv('USERIO_CORE_READ_VALIDATION', 'rust' if evaluator else 'python')
    monkeypatch.setenv('USERIO_CONNECTORS_V1', '[]')
    if evaluator:
        monkeypatch.setitem(sys.modules, '_userio_core', SimpleNamespace(evaluate=evaluator))
    store = SQLiteUserIOStore(tmp_path / 'state.sqlite3')
    outbox = MemberOutbox(overrides)
    service = UserIOService(store, None, None, telegram_outbox=outbox)
    store.register_account(account_id=ACCOUNT, provider='telegram', display_name='Fixture',
                           can_read=True, can_reply=True, credential_ref='telegram-qr:fixture')
    peer = '-42' if kind == 'group' else '-10042'
    room = store.create_conversation('telegram', 'Fixture room', account_ref=ACCOUNT,
                                     peer_id=peer, conversation_kind=kind)
    api = Messenger(store, service, store.owner())
    payload = {'conversation_id': room['id'], 'participant_id': MEMBER}
    if operation == 'group_remove' and kind == 'channel':
        payload['ban_on_supergroup'] = True
    action = api.propose_telegram_admin(ACCOUNT, operation, payload, 'fixture-member-action-01')
    return store, api, outbox, action


def exercise(world, *, first_accepts=False):
    store, api, outbox, action = world
    try:
        settled = api.approve(action['id'], action['hash'], True)
        if not first_accepts:
            assert settled['status'] == 'sending' and settled['receipt'] is None
            assert settled['reconciliation'] == 'pending'
            assert outbox.writes == [action['id']]
            settled = api.action_status(action['id'])
        assert settled['status'] == 'accepted' and settled['reconciliation'] == 'verified'
        assert settled['receipt']['result']['participant_id'] == MEMBER
        assert api.approve(action['id'], action['hash'], True) == settled
        assert outbox.writes == [action['id']]
        assert outbox.reads == [(ACCOUNT, action['id'])] * (1 if first_accepts else 2)
    finally:
        store.close()


@pytest.mark.parametrize('operation,kind,overrides', [
    ('group_invite', 'group', {'status': 'partial'}),
    ('group_remove', 'group', {'status': 'partial'}),
    ('group_invite', 'group', {'peer_id': -42}),
    ('group_remove', 'group', {'participant_id': 99}),
    ('group_invite', 'group', {'conversation_kind': 'channel'}),
    ('group_remove', 'channel', {'effect': None}),
    ('group_remove', 'channel', {'effect': 'remove'}),
    ('group_remove', 'group', {'effect': 'ban'}),
    ('group_invite', 'group', {'readback_verified': False}),
    ('group_remove', 'channel', {'account_id': 'telegram:999'}),
    ('group_invite', 'group', {'receipt': 'telegram-admin:foreign'}),
    ('group_invite', 'group', {'status': {'complete': True}}),
])
def test_invalid_member_readback_cannot_settle_lost_ack(tmp_path, monkeypatch, operation, kind, overrides):
    exercise(world(tmp_path, monkeypatch, operation, kind, overrides))


@pytest.mark.parametrize('operation,kind', [('group_invite','group'), ('group_invite','channel'),
                                           ('group_remove','group'), ('group_remove','channel')])
def test_native_complete_membership_proof_remains_accepted(tmp_path, monkeypatch, operation, kind):
    exercise(world(tmp_path, monkeypatch, operation, kind, {}), first_accepts=True)


def fixture_rows():
    import json
    from pathlib import Path
    return json.loads((Path(__file__).resolve().parents[1] /
                       'rust/userio-core/tests/fixtures/telegram_member_readback_v1.json').read_text())


@pytest.mark.parametrize('row', fixture_rows(), ids=lambda row: row['id'])
def test_member_readback_reference_fixture(row):
    from universal_userio.telegram_member_readback import verified_member_readback
    assert verified_member_readback(**row['input']) is row['valid']


@pytest.mark.parametrize('failure', ['wrong-id', 'malformed', 'exception'])
def test_failed_selected_core_cannot_settle_or_replay_member(tmp_path, monkeypatch, failure):
    import json
    from universal_userio.telegram_member_readback import verified_member_readback
    seen = []
    def evaluate(raw):
        request = json.loads(raw)
        assert request['operation'] == 'telegram_member.validate_readback'
        seen.append(request['input'])
        result = {'valid': verified_member_readback(**request['input'])}
        if len(seen) == 1:
            if failure == 'exception':
                raise RuntimeError('synthetic binding failure')
            if failure == 'wrong-id':
                request['request_id'] = 'foreign'
            if failure == 'malformed':
                result = {'valid':1}
        return json.dumps({'version':1, 'request_id':request['request_id'], 'ok':True,
                           'result':result}).encode()
    exercise(world(tmp_path, monkeypatch, 'group_remove', 'channel', {}, evaluator=evaluate))
    assert len(seen) == 2 and all(row['ban_on_supergroup'] for row in seen)


def test_actual_native_member_readback_when_explicit_gate(tmp_path, monkeypatch):
    import os
    from universal_userio.telegram_member_readback import verified_member_readback
    if os.environ.get('USERIO_TEST_NATIVE_CORE') != '1':
        pytest.skip('native extension build gate not requested')
    import _userio_core
    for row in fixture_rows():
        assert verified_member_readback(**row['input'], evaluator=_userio_core.evaluate) is row['valid']
    exercise(world(tmp_path, monkeypatch, 'group_remove', 'channel', {'effect': None},
                   evaluator=_userio_core.evaluate))
