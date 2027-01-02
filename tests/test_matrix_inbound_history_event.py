"""Incoming Matrix verified answer -> local history only; synthetic QA, no voice I/O."""
import dataclasses
import time
import uuid

import pytest

from test_matrix_inbound_calls import load, call, QA_CALLER, QA_CALLEE
from universal_userio.store import SQLiteUserIOStore
from universal_userio.service import UserIOService


@pytest.fixture
def scenario(tmp_path):
    module = load()
    store = SQLiteUserIOStore(tmp_path / 'synthetic.sqlite')
    service = UserIOService(store, object(), object())
    account = 'matrix:synthetic-history'
    store.register_account(account_id=account, provider='matrix', display_name='Synthetic QA',
        can_read=True, can_reply=True, credential_ref='connector:synthetic')
    fixture = call(module, caller=QA_CALLER, joined=(QA_CALLEE, QA_CALLER))
    calls = []
    valid = [True]
    in_call = [False]

    class Reader:
        def poll(self, cursor):
            return [dataclasses.replace(fixture, device_in_call=in_call[0])], 'next'

    class Vault:
        def load(self, credential_ref, *, user_id, provider):
            assert credential_ref == 'connector:synthetic'
            return {'homeserver': 'https://fixture.invalid', 'access_token': 'synthetic',
                    'matrix_user_id': QA_CALLEE, 'device_id': 'synthetic'}

    def answer(request):
        calls.append(request['call']['engine_call_id'])
        return {'type': 'receipt', 'state': 'answered', 'text': 'synthetic',
                'callId': calls[-1], 'turns': 1,
                'cleanup_acknowledged': True, 'local_speech_acknowledged': valid[0]}

    def worker(reader_factory=None):
        return module.MatrixInboundCallWorker(service, allowed_accounts=(QA_CALLEE,),
            rtc_auth_url='https://fixture.invalid', reader_factory=reader_factory or (lambda *_: Reader()),
            answers=answer, vault=Vault())

    def rows():
        return [dict(row) for row in store._connection.execute(
            "SELECT m.message_id,m.sender,m.direction,m.body,c.source,c.account_ref,c.peer_id "
            "FROM messages m JOIN conversations c ON m.conversation_id=c.id").fetchall()]

    yield module, store, service, account, fixture, calls, valid, worker, rows
    store.close()


def _verified_record(mod, store, account, call_):
    key = call_.key
    engine = str(uuid.uuid5(uuid.NAMESPACE_URL, key))
    return {
        'call_id': call_.receipt_id(account),
        'user_id': store.default_user_id,
        'account_ref': account,
        'matrix_user_id': QA_CALLEE,
        'room_id': call_.room_id,
        'target': call_.caller,
        'direction': 'incoming',
        'status': 'sent',
        'answered': True,
        'engine_call_id': engine,
        'history_event_key': key,
        'history_event_at': time.time(),
        'result': {'type': 'receipt', 'state': 'answered', 'text': 'synthetic',
                   'callId': engine, 'turns': 1,
                   'cleanup_acknowledged': True, 'local_speech_acknowledged': True},
    }


def test_verified_incoming_receipt_projects_exactly_one_local_event(scenario, tmp_path):
    mod, store, service, account, call_, calls, valid, worker, rows = scenario
    w = worker()
    assert w.poll_once() == 1
    receipt_id = call_.receipt_id(account)
    event = rows()
    assert len(event) == 1
    assert event[0] == {'message_id': 'matrixcall-' + receipt_id + '-answered',
        'sender': calls[0], 'direction': 'system',
        'body': 'Входящий звонок принят через Matrix', 'source': account,
        'account_ref': account, 'peer_id': call_.room_id}
    assert calls[0] == str(uuid.uuid5(uuid.NAMESPACE_URL, call_.key))
    # Answering again can never duplicate the history event: idempotent by event id.
    assert w.poll_once() == 1 and len(calls) == 2
    assert worker().poll_once() == 1 and len(calls) == 3
    assert rows() == event
    assert not list(tmp_path.rglob('call.json'))


def test_matrix_history_precheck_and_ingress_share_selected_peer_key(scenario, monkeypatch):
    import json
    mod, store, service, account, call_, calls, valid, worker, rows = scenario
    seen = []
    def evaluate(raw):
        req = json.loads(raw)
        assert req["operation"] == "peer.conversation_key"
        value = req["input"]
        assert value["source"] == value["account_ref"] == account and value["peer_id"] == call_.room_id
        seen.append(value)
        return json.dumps({"version": 1, "request_id": req["request_id"], "ok": True,
            "result": {"conversation_key": account + ":" + call_.room_id}}).encode()
    monkeypatch.setattr(store, "_core_read_evaluator", evaluate)
    assert worker().poll_once() == 1 and len(rows()) == 1 and len(calls) == 1
    assert len(seen) == 2 and seen[0] == seen[1]


def test_failed_history_projection_survives_worker_restart(scenario, monkeypatch, tmp_path):
    mod, store, service, account, call_, calls, valid, worker, rows = scenario
    original = service.receive

    def fail(*args, **kwargs):
        raise RuntimeError('synthetic local insertion failure')

    class Quiet:
        def poll(self, cursor):
            return [], 'quiet'

    monkeypatch.setattr(service, 'receive', fail)
    assert worker().poll_once() == 1 and len(calls) == 1 and rows() == []
    pending, = tmp_path.glob('*.matrix-history-outbox/*.json')
    assert '"text"' not in pending.read_text()
    monkeypatch.setattr(service, 'receive', original)
    assert worker(lambda *_: Quiet()).poll_once() == 0
    assert len(rows()) == 1 and len(calls) == 1 and not pending.exists()
    event = rows()
    assert worker(lambda *_: Quiet()).poll_once() == 0 and rows() == event


def test_pending_history_retries_when_no_call_needs_answer(scenario, monkeypatch, tmp_path):
    mod, store, service, account, call_, calls, valid, worker, rows = scenario
    original = service.receive
    projections = []

    class Reader:
        def poll(self, cursor):
            if cursor is None:
                return [call_], 'joined'
            if cursor == 'joined':
                return [dataclasses.replace(call_, device_in_call=True)], 'quiet'
            return [], 'quiet'

    def fail_once(*args, **kwargs):
        projections.append(1)
        if len(projections) == 1:
            raise RuntimeError('synthetic local insertion failure')
        return original(*args, **kwargs)

    monkeypatch.setattr(service, 'receive', fail_once)
    w = worker(lambda *_: Reader())
    assert w.poll_once() == 1 and len(calls) == 1 and rows() == []
    assert w.poll_once() == 0 and len(calls) == 1
    assert len(rows()) == 1 and len(projections) == 2
    event = rows()
    assert w.poll_once() == 0 and rows() == event
    assert len(calls) == 1 and len(projections) == 2
    assert not list(tmp_path.rglob('call.json'))



def test_pending_history_is_not_replayed_after_account_revoked(scenario, monkeypatch):
    mod, store, service, account, call_, calls, valid, worker, rows = scenario
    original = service.receive

    class Reader:
        def poll(self, cursor):
            return ([call_] if cursor is None else []), 'quiet'

    def fail(*args, **kwargs):
        raise RuntimeError('synthetic local insertion failure')

    monkeypatch.setattr(service, 'receive', fail)
    w = worker(lambda *_: Reader())
    assert w.poll_once() == 1 and len(calls) == 1 and rows() == []
    monkeypatch.setattr(service, 'receive', original)
    with store._connection:
        store._connection.execute("UPDATE provider_accounts SET enabled=0 WHERE id=?", (account,))
    assert w.poll_once() == 0 and rows() == []
    with store._connection:
        store._connection.execute("UPDATE provider_accounts SET enabled=1 WHERE id=?", (account,))
    assert w.poll_once() == 0 and len(calls) == 1 and rows() == []


def test_unverified_receipt_never_projects(scenario):
    mod, store, service, account, call_, calls, valid, worker, rows = scenario
    valid[0] = False
    assert worker().poll_once() == 0 and len(calls) == 1
    assert worker().poll_once() == 0 and len(calls) == 2 and rows() == []


@pytest.mark.parametrize('bad', ['foreign_account', 'foreign_engine', 'foreign_room',
                                 'foreign_owner', 'old_receipt'])
def test_unowned_or_pre_migration_receipt_never_projects(scenario, bad):
    mod, store, service, account, call_, calls, valid, worker, rows = scenario
    owned = {'id': account, 'user_id': store.default_user_id,
             'credential_ref': 'connector:synthetic'}
    record = _verified_record(mod, store, account, call_)
    if bad == 'foreign_account':
        record['account_ref'] = 'matrix:foreign'
    elif bad == 'foreign_engine':
        record['engine_call_id'] = '11111111-1111-4111-8111-111111111111'
    elif bad == 'foreign_room':
        record['room_id'] = '!foreign:fixture.invalid'
    elif bad == 'foreign_owner':
        record['user_id'] = 'foreign'
    else:
        record.pop('history_event_at', None)
    worker()._project_verified_history(record, account=owned, own_user_id=QA_CALLEE,
                                       call=call_, receipt_id=record['call_id'])
    assert rows() == []


def test_commit_before_projection_completion_is_idempotent_by_event_id(scenario, monkeypatch):
    mod, store, service, account, call_, calls, valid, worker, rows = scenario
    original = service.receive
    def commit_then_fail(*a, **kw):
        original(*a, **kw)
        raise RuntimeError('synthetic crash after local insert')
    monkeypatch.setattr(service, 'receive', commit_then_fail)
    assert worker().poll_once() == 1 and len(calls) == 1 and len(rows()) == 1
    monkeypatch.setattr(service, 'receive', original)
    assert worker().poll_once() == 1 and len(calls) == 2 and len(rows()) == 1
    assert worker().poll_once() == 1 and len(calls) == 3 and len(rows()) == 1


def test_conflicting_native_event_is_preserved_before_any_ingest(scenario, monkeypatch):
    from universal_userio.contracts import InboxMessage
    mod, store, service, account, call_, calls, valid, worker, rows = scenario
    original = service.receive
    def fail(*a, **kw):
        raise RuntimeError('synthetic failure before local insert')
    monkeypatch.setattr(service, 'receive', fail)
    assert worker().poll_once() == 1 and rows() == []
    receipt_id = call_.receipt_id(account)
    monkeypatch.setattr(service, 'receive', original)
    original(InboxMessage(account, 'matrixcall-' + receipt_id + '-answered',
        'foreign-engine', 'unrelated synthetic message', 10, peer_id=call_.room_id,
        direction='outgoing', conversation_kind='direct'),
        route_id='matrix-read-only', user_id=store.default_user_id, account_ref=account)
    before = [tuple(r) for r in store._connection.execute(
        'SELECT sender,body,direction,received_at,deleted_at FROM messages').fetchall()]
    assert len(before) == 1
    traces = []
    store._connection.set_trace_callback(traces.append)
    try:
        assert worker().poll_once() == 1 and len(calls) == 2
    finally:
        store._connection.set_trace_callback(None)
    assert not any(sql.lstrip().upper().startswith(('INSERT', 'UPDATE', 'DELETE', 'REPLACE'))
                   for sql in traces), traces
    after = [tuple(r) for r in store._connection.execute(
        'SELECT sender,body,direction,received_at,deleted_at FROM messages').fetchall()]
    assert after == before


def test_deleted_exact_id_is_not_revived(scenario, monkeypatch):
    mod, store, service, account, call_, calls, valid, worker, rows = scenario
    original = service.receive
    def commit_then_fail(*a, **kw):
        original(*a, **kw)
        raise RuntimeError('synthetic crash after local insert')
    monkeypatch.setattr(service, 'receive', commit_then_fail)
    assert worker().poll_once() == 1 and len(rows()) == 1
    with store._connection:
        store._connection.execute('UPDATE messages SET deleted_at=99')
    monkeypatch.setattr(service, 'receive', original)
    assert worker().poll_once() == 1 and len(calls) == 2
    assert store._connection.execute('SELECT deleted_at FROM messages').fetchone()[0] == 99


def test_competing_projection_workers_share_one_atomic_insert(scenario, monkeypatch):
    import threading
    mod, store, service, account, call_, calls, valid, worker, rows = scenario
    record = _verified_record(mod, store, account, call_)
    owned = {'id': account, 'user_id': store.default_user_id,
             'credential_ref': 'connector:synthetic'}
    original = service.receive
    second_store = SQLiteUserIOStore(store._path)
    second = UserIOService(second_store, object(), object())
    second_begin = threading.Event()
    first_ready = threading.Event()
    insertion_attempts = []
    failures = []
    second_store._connection.set_trace_callback(
        lambda sql: second_begin.set() if sql.strip().upper() == 'BEGIN IMMEDIATE' else None)
    second_original = second.receive
    def first_insert(*a, **kw):
        assert store._connection.in_transaction
        insertion_attempts.append('first')
        first_ready.set()
        assert second_begin.wait(5)
        return original(*a, **kw)
    def second_insert(*a, **kw):
        insertion_attempts.append('second')
        return second_original(*a, **kw)
    monkeypatch.setattr(service, 'receive', first_insert)
    monkeypatch.setattr(second, 'receive', second_insert)
    one = worker()
    two = worker()
    two.service = second
    def projection(w):
        try:
            w._project_verified_history(record, account=owned, own_user_id=QA_CALLEE,
                                        call=call_, receipt_id=record['call_id'])
        except BaseException as e:
            failures.append(e)
    t1 = threading.Thread(target=projection, args=(one,))
    t2 = threading.Thread(target=projection, args=(two,))
    try:
        t1.start()
        assert first_ready.wait(5)
        t2.start()
        t1.join(10)
        t2.join(10)
        assert not t1.is_alive() and not t2.is_alive()
        assert not failures, failures
        assert insertion_attempts == ['first'] and len(rows()) == 1
    finally:
        second_store._connection.set_trace_callback(None)
        second_store.close()


def test_pending_projection_does_not_rollback_another_store_transaction(scenario, monkeypatch):
    from universal_userio import semantic_index
    mod, store, service, account, call_, calls, valid, worker, rows = scenario
    original = service.receive
    def fail(*a, **kw):
        raise RuntimeError('synthetic pre-insert failure')
    monkeypatch.setattr(service, 'receive', fail)
    class Reader:
        def poll(self, cursor):
            return ([call_] if cursor is None else []), 'quiet'
    w = worker(lambda *_: Reader())
    assert w.poll_once() == 1 and rows() == []
    monkeypatch.setattr(service, 'receive', original)
    semantic_index.initialize(store)
    # This is the real helper used by index_rows, whose caller commits later.
    semantic_index._write_state(store, store.default_user_id, 'synthetic-index',
        {'rowid': 42, 'conversation_id': 'synthetic', 'message_id': 'synthetic'},
        1, 'synthetic-digest', 'indexed')
    db = store._connection
    assert db.in_transaction
    assert db.execute('SELECT count(*) FROM search_vector_state_v2').fetchone()[0] == 1
    assert w.poll_once() == 0 and len(calls) == 1 and rows() == []
    assert db.in_transaction
    assert db.execute('SELECT count(*) FROM search_vector_state_v2').fetchone()[0] == 1
    db.commit()
    assert w.poll_once() == 0 and len(calls) == 1 and len(rows()) == 1
    assert db.execute('SELECT count(*) FROM search_vector_state_v2').fetchone()[0] == 1
