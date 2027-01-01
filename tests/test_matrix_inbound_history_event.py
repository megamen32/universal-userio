"""Incoming Matrix receipt -> local history only; synthetic QA, no voice I/O."""
import pytest

from test_matrix_inbound_calls import load,call,QA_CALLER,QA_CALLEE
from universal_userio.store import SQLiteUserIOStore
from universal_userio.service import UserIOService


@pytest.fixture
def scenario(tmp_path):
    module=load()
    store=SQLiteUserIOStore(tmp_path/'synthetic.sqlite')
    service=UserIOService(store,object(),object())
    account='matrix:synthetic-history'
    store.register_account(account_id=account,provider='matrix',display_name='Synthetic QA',
        can_read=True,can_reply=True,credential_ref='connector:synthetic')
    fixture=call(module,caller=QA_CALLER,joined=(QA_CALLEE,QA_CALLER))
    calls=[]; valid=[True]
    class Reader:
        def refresh(self,previous): return previous
        def poll(self,cursor):
            from dataclasses import replace
            # The reader observes the device in the ongoing call after its first answer.
            return [replace(fixture, own_device_joined=bool(calls))],'next'
    class Vault:
        def load(self,credential_ref,*,user_id,provider):
            assert credential_ref=='connector:synthetic'
            return {'homeserver':'https://fixture.invalid','access_token':'synthetic',
                    'matrix_user_id':QA_CALLEE,'device_id':'synthetic'}
    def answer(request):
        calls.append(request['call']['engine_call_id'])
        return {'type':'receipt','state':'answered','text':'synthetic','callId':calls[-1],
                 'turns':1,'cleanup_acknowledged':True,'local_speech_acknowledged':valid[0]}
    root=tmp_path/'calls'
    def worker():
        return module.MatrixInboundCallWorker(service,allowed_accounts=(QA_CALLEE,),
            rtc_auth_url='https://fixture.invalid',call_root=root,
            reader_factory=lambda *_:Reader(),answers=answer,vault=Vault())
    def rows():
        return [dict(row) for row in store._connection.execute(
            "SELECT m.message_id,m.sender,m.direction,m.body,c.source,c.account_ref,c.peer_id "
            "FROM messages m JOIN conversations c ON m.conversation_id=c.id").fetchall()]
    yield module,store,service,account,fixture,calls,valid,root,worker,rows
    store.close()


def test_verified_incoming_receipt_projects_exactly_one_local_event(scenario):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    w=worker()
    assert w.poll_once()==1
    receipt=mod.load_receipt(root,call_.receipt_id(account))
    assert receipt['status']=='sent' and receipt['answered'] is True
    assert receipt['engine_call_id']==calls[0] and receipt['direction']=='incoming'
    assert w.poll_once()==0 and worker().poll_once()==0 and len(calls)==1
    event=rows()
    assert len(event)==1
    assert event[0]=={'message_id':'matrixcall-'+receipt['call_id']+'-answered',
        'sender':receipt['engine_call_id'],'direction':'system',
        'body':'Входящий звонок принят через Matrix','source':account,
        'account_ref':account,'peer_id':call_.room_id}
    assert mod.load_receipt(root,call_.receipt_id(account))['history_event_written'] is True


def test_reanswer_does_not_duplicate_or_mutate_first_history(scenario):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    assert worker().poll_once()==1
    old=mod.load_receipt(root,call_.receipt_id(account))
    before=rows()
    assert len(before)==1 and old["history_event_written"] is True

    class CurrentCallerWithoutOwnMembership:
        def refresh(self,previous): return previous
        def poll(self,cursor): return [call_],"next"

    restarted=worker()
    restarted.reader_factory=lambda *_:CurrentCallerWithoutOwnMembership()
    assert restarted.poll_once()==1 and len(calls)==2
    assert rows()==before
    assert mod.load_receipt(root,call_.receipt_id(account))==old


def test_matrix_history_precheck_and_ingress_share_selected_peer_key(scenario,monkeypatch):
    import json
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    seen=[]
    def evaluate(raw):
        req=json.loads(raw)
        assert req["operation"]=="peer.conversation_key"
        value=req["input"]
        assert value["source"]==value["account_ref"]==account and value["peer_id"]==call_.room_id
        seen.append(value)
        return json.dumps({"version":1,"request_id":req["request_id"],"ok":True,
            "result":{"conversation_key":account+":"+call_.room_id}}).encode()
    monkeypatch.setattr(store,"_core_read_evaluator",evaluate)
    assert worker().poll_once()==1 and len(rows())==1 and len(calls)==1
    assert len(seen)==2 and seen[0]==seen[1]


def test_verified_receipt_recovers_after_history_projection_failure(scenario,monkeypatch):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def fail(*a,**kw):
        raise RuntimeError('synthetic local insertion failure')
    monkeypatch.setattr(service,'receive',fail)
    assert worker().poll_once()==1 and len(calls)==1 and rows()==[]
    receipt=mod.load_receipt(root,call_.receipt_id(account))
    assert receipt['status']=='sent' and receipt['answered'] is True
    monkeypatch.setattr(service,'receive',original)
    assert worker().poll_once()==0
    assert len(rows())==1 and len(calls)==1
    assert worker().poll_once()==0 and len(rows())==1 and len(calls)==1


def test_verified_receipt_recovers_in_quiet_sync_without_reanswer(scenario,monkeypatch):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    w=worker()
    original=service.receive
    def fail(*a,**kw):
        raise RuntimeError("synthetic transient history store failure")
    monkeypatch.setattr(service,"receive",fail)
    assert w.poll_once()==1 and len(calls)==1 and rows()==[]
    receipt=mod.load_receipt(root,call_.receipt_id(account))
    assert receipt["answered"] is True and not receipt.get("history_event_written")

    class QuietReader:
        def poll(self,cursor): return [],"quiet"

    w.reader_factory=lambda *_:QuietReader()
    monkeypatch.setattr(service,"receive",original)
    assert w.poll_once()==0
    assert len(calls)==1 and len(rows())==1
    assert mod.load_receipt(root,call_.receipt_id(account))["history_event_written"] is True
    assert w.poll_once()==0 and len(calls)==1 and len(rows())==1


def test_quiet_history_retry_checks_current_account_admission(scenario,monkeypatch):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    w=worker()
    original=service.receive
    def fail(*a,**kw):
        raise RuntimeError("synthetic transient history store failure")
    monkeypatch.setattr(service,"receive",fail)
    assert w.poll_once()==1 and len(calls)==1 and rows()==[]

    class QuietReader:
        def poll(self,cursor): return [],"quiet"

    w.reader_factory=lambda *_:QuietReader()
    monkeypatch.setattr(service,"receive",original)
    with store._connection:
        store._connection.execute("UPDATE provider_accounts SET enabled=0 WHERE id=?",(account,))
    assert w.poll_once()==0 and len(calls)==1 and rows()==[]
    with store._connection:
        store._connection.execute("UPDATE provider_accounts SET enabled=1 WHERE id=?",(account,))
    assert w.poll_once()==0 and len(calls)==1 and len(rows())==1


def test_restart_recovers_verified_history_in_quiet_sync(scenario,monkeypatch):
    from universal_userio.matrix_calls import MatrixCalls
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def fail(*a,**kw):
        raise RuntimeError("synthetic history database failure")
    monkeypatch.setattr(service,"receive",fail)
    assert worker().poll_once()==1 and len(calls)==1 and rows()==[]
    receipt_id=call_.receipt_id(account)
    legacy=MatrixCalls(service,root=root).get(receipt_id,store.default_user_id)
    assert legacy["answered"] is True and not legacy.get("history_event_written")
    assert "credential_ref" not in legacy and "history_call_identity" not in legacy

    class QuietReader:
        def poll(self,cursor): return [],"quiet"

    monkeypatch.setattr(service,"receive",original)
    for _ in range(2):
        restarted=worker()
        restarted.reader_factory=lambda *_:QuietReader()
        assert restarted.poll_once()==0 and len(calls)==1 and len(rows())==1
    assert MatrixCalls(service,root=root).get(receipt_id,store.default_user_id)["history_event_written"] is True


def test_restart_history_pending_does_not_cross_owner_or_account(scenario,monkeypatch):
    from types import SimpleNamespace
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def fail(*a,**kw):
        raise RuntimeError("synthetic history database failure")
    monkeypatch.setattr(service,"receive",fail)
    assert worker().poll_once()==1 and len(calls)==1 and rows()==[]
    monkeypatch.setattr(service,"receive",original)
    other=store.register_user("fixture-other-owner","fictional-test-password")
    for user,account_id in ((store.default_user_id,"matrix:other-account"),
                            (other.user_id,account)):
        store.register_account(account_id=account_id,provider="matrix",display_name="Synthetic control",
            can_read=True,can_reply=True,credential_ref="connector:synthetic",user_id=user)
    with store._connection:
        store._connection.execute("UPDATE provider_accounts SET enabled=0 WHERE user_id=? AND id=?",
                                  (store.default_user_id,account))

    class QuietReader:
        def poll(self,cursor): return [],"quiet"

    def restarted():
        w=worker()
        w.reader_factory=lambda *_:QuietReader()
        w.vault=SimpleNamespace(load=lambda *args,**kw: {
            "homeserver":"https://fixture.invalid","access_token":"synthetic",
            "matrix_user_id":QA_CALLEE,"device_id":"synthetic"})
        return w

    assert restarted().poll_once()==0 and len(calls)==1 and rows()==[]
    with store._connection:
        store._connection.execute("UPDATE provider_accounts SET enabled=1 WHERE user_id=? AND id=?",
                                  (store.default_user_id,account))
    assert restarted().poll_once()==0 and len(calls)==1 and len(rows())==1


def test_verified_pending_is_durable_before_compatibility_copy(scenario,monkeypatch):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original_write=mod.write_receipt
    def fail_copy(*a,**kw):
        raise OSError("synthetic compatibility copy failure")
    monkeypatch.setattr(mod,"write_receipt",fail_copy)
    assert worker().poll_once()==0 and len(calls)==1 and rows()==[]
    receipt_id=call_.receipt_id(account)
    assert mod.load_receipt(root,receipt_id) is None
    monkeypatch.setattr(mod,"write_receipt",original_write)

    class QuietReader:
        def poll(self,cursor): return [],"quiet"

    restarted=worker()
    restarted.reader_factory=lambda *_:QuietReader()
    assert restarted.poll_once()==0 and len(calls)==1 and len(rows())==1
    assert mod.load_receipt(root,receipt_id)["history_event_written"] is True


def test_legacy_receipt_without_durable_binding_not_guessed_on_restart(scenario,monkeypatch):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def fail(*a,**kw):
        raise RuntimeError("synthetic history database failure")
    monkeypatch.setattr(service,"receive",fail)
    assert worker().poll_once()==1 and rows()==[]
    receipt_id=call_.receipt_id(account)
    record=mod.load_receipt(root,receipt_id)
    legacy_root=root.parent/"legacy-calls"
    mod.write_receipt(legacy_root,receipt_id,record)
    monkeypatch.setattr(service,"receive",original)

    class QuietReader:
        def poll(self,cursor): return [],"quiet"

    restarted=worker()
    restarted.call_root=legacy_root
    restarted.reader_factory=lambda *_:QuietReader()
    assert restarted.poll_once()==0 and len(calls)==1 and rows()==[]
    assert mod.load_receipt(legacy_root,receipt_id)==record


def test_restart_history_pending_refuses_symlink(scenario,monkeypatch):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def fail(*a,**kw):
        raise RuntimeError("synthetic history database failure")
    monkeypatch.setattr(service,"receive",fail)
    assert worker().poll_once()==1 and rows()==[]
    pending=list(root.glob(".matrix-incoming-history-v1/*/*.json"))
    assert len(pending)==1
    exact=pending[0].read_bytes()
    outside=root.parent/"outside.json"
    outside.write_bytes(exact)
    pending[0].unlink()
    pending[0].symlink_to(outside)
    monkeypatch.setattr(service,"receive",original)

    class QuietReader:
        def poll(self,cursor): return [],"quiet"

    restarted=worker()
    restarted.reader_factory=lambda *_:QuietReader()
    assert restarted.poll_once()==0 and len(calls)==1 and rows()==[]
    assert outside.read_bytes()==exact
    assert pending[0].is_symlink()


def test_restart_pending_does_not_follow_rotated_credential(scenario,monkeypatch):
    from types import SimpleNamespace
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def fail(*a,**kw):
        raise RuntimeError("synthetic history database failure")
    monkeypatch.setattr(service,"receive",fail)
    assert worker().poll_once()==1 and rows()==[]
    monkeypatch.setattr(service,"receive",original)

    class QuietReader:
        def poll(self,cursor): return [],"quiet"

    def restarted():
        w=worker()
        w.reader_factory=lambda *_:QuietReader()
        w.vault=SimpleNamespace(load=lambda *args,**kw: {
            "homeserver":"https://fixture.invalid","access_token":"synthetic",
            "matrix_user_id":QA_CALLEE,"device_id":"synthetic"})
        return w

    with store._connection:
        store._connection.execute("UPDATE provider_accounts SET credential_ref='connector:rotated' WHERE id=?",
                                  (account,))
    assert restarted().poll_once()==0 and len(calls)==1 and rows()==[]
    with store._connection:
        store._connection.execute("UPDATE provider_accounts SET credential_ref='connector:synthetic' WHERE id=?",
                                  (account,))
    assert restarted().poll_once()==0 and len(calls)==1 and len(rows())==1


@pytest.mark.parametrize("malformed",["version","identity","receipt","credential"])
def test_restart_refuses_tampered_pending_binding(scenario,monkeypatch,malformed):
    import json
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def fail(*a,**kw):
        raise RuntimeError("synthetic history database failure")
    monkeypatch.setattr(service,"receive",fail)
    assert worker().poll_once()==1 and rows()==[]
    pending=list(root.glob(".matrix-incoming-history-v1/*/*.json"))
    assert len(pending)==1
    exact=pending[0].read_bytes()
    record=json.loads(exact)
    if malformed=="version":
        record["version"]=2
    elif malformed=="identity":
        record["identity"]["membership_id"]="unrelated-fixture"
    elif malformed=="receipt":
        record["receipt"]["result"]["local_speech_acknowledged"]=False
    else:
        record["credential_ref"]="connector:foreign"
    changed=json.dumps(record).encode()
    pending[0].write_bytes(changed)
    monkeypatch.setattr(service,"receive",original)

    class QuietReader:
        def poll(self,cursor): return [],"quiet"

    w=worker()
    w.reader_factory=lambda *_:QuietReader()
    assert w.poll_once()==0 and len(calls)==1 and rows()==[]
    assert pending[0].read_bytes()==changed
    pending[0].write_bytes(exact)
    w=worker()
    w.reader_factory=lambda *_:QuietReader()
    assert w.poll_once()==0 and len(calls)==1 and len(rows())==1
    assert not pending[0].exists()


def test_restart_pending_history_work_is_bounded_per_poll(scenario,monkeypatch):
    from dataclasses import replace
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def fail(*a,**kw):
        raise RuntimeError("synthetic history database failure")

    class FixtureCalls:
        def refresh(self,previous): return previous
        def poll(self,cursor):
            return [replace(call_,event_id=f"$fixture{i}",membership_id=f"fixture-{i}")
                    for i in range(18)],"next"

    w=worker()
    w.reader_factory=lambda *_:FixtureCalls()
    monkeypatch.setattr(service,"receive",fail)
    assert w.poll_once()==18 and len(calls)==18 and rows()==[]
    monkeypatch.setattr(service,"receive",original)

    class QuietReader:
        def poll(self,cursor): return [],"quiet"

    restarted=worker()
    restarted.reader_factory=lambda *_:QuietReader()
    assert restarted.poll_once()==0 and len(calls)==18
    assert 0<len(rows())<=16
    for _ in range(3):
        assert restarted.poll_once()==0 and len(calls)==18
    assert len(rows())==18


def test_unverified_receipt_never_projects_or_reanswers(scenario):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    valid[0]=False
    assert worker().poll_once()==0 and len(calls)==1
    assert worker().poll_once()==0 and len(calls)==1 and rows()==[]


@pytest.mark.parametrize('bad', ['foreign_account','foreign_engine','foreign_room','foreign_owner','old_receipt'])
def test_unowned_or_pre_migration_receipt_never_projects(scenario,monkeypatch,bad):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    real_receive=service.receive
    def fail(*a,**kw): raise RuntimeError('synthetic local insertion failure')
    monkeypatch.setattr(service,'receive',fail)
    assert worker().poll_once()==1 and rows()==[]
    receipt_id=call_.receipt_id(account)
    record=mod.load_receipt(root,receipt_id)
    if bad=='foreign_account':
        record['account_ref']='matrix:foreign'
    elif bad=='foreign_engine':
        record['engine_call_id']='11111111-1111-4111-8111-111111111111'
    elif bad=='foreign_room':
        record['room_id']='!foreign:fixture.invalid'
    elif bad=='foreign_owner':
        record['user_id']='foreign'
    else:
        record.pop('history_event_at',None)
    mod.write_receipt(root,receipt_id,record)
    monkeypatch.setattr(service,'receive',real_receive)
    assert worker().poll_once()==0 and len(calls)==1 and rows()==[]


def test_commit_before_projection_marker_is_idempotent(scenario,monkeypatch):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def commit_then_fail(*a,**kw):
        original(*a,**kw)
        raise RuntimeError('synthetic crash after local insert')
    monkeypatch.setattr(service,'receive',commit_then_fail)
    assert worker().poll_once()==1 and len(calls)==1 and len(rows())==1
    old=mod.load_receipt(root,call_.receipt_id(account))
    assert old.get('history_event_written') is not True
    monkeypatch.setattr(service,'receive',original)
    assert worker().poll_once()==0 and len(calls)==1 and len(rows())==1
    new=mod.load_receipt(root,call_.receipt_id(account))
    assert new['history_event_written'] is True
    assert new['history_event_at']==old['history_event_at']


def test_conflicting_native_event_is_preserved_before_any_ingest(scenario,monkeypatch):
    from universal_userio.contracts import InboxMessage
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def fail(*a,**kw): raise RuntimeError('synthetic failure before local insert')
    monkeypatch.setattr(service,'receive',fail)
    assert worker().poll_once()==1 and rows()==[]
    record=mod.load_receipt(root,call_.receipt_id(account))
    monkeypatch.setattr(service,'receive',original)
    original(InboxMessage(account,'matrixcall-'+record['call_id']+'-answered',
        'foreign-engine','unrelated synthetic message',10,peer_id=call_.room_id,
        direction='outgoing',conversation_kind='direct'),
        route_id='matrix-read-only',user_id=store.default_user_id,account_ref=account)
    before=[tuple(r) for r in store._connection.execute(
        'SELECT sender,body,direction,received_at,deleted_at FROM messages').fetchall()]
    assert len(before)==1
    traces=[]
    store._connection.set_trace_callback(traces.append)
    try:
        assert worker().poll_once()==0 and len(calls)==1
    finally:
        store._connection.set_trace_callback(None)
    assert not any(sql.lstrip().upper().startswith(('INSERT','UPDATE','DELETE','REPLACE'))
                   for sql in traces),traces
    after=[tuple(r) for r in store._connection.execute(
        'SELECT sender,body,direction,received_at,deleted_at FROM messages').fetchall()]
    assert after==before
    assert mod.load_receipt(root,record['call_id']).get('history_event_written') is not True

def test_deleted_exact_id_is_not_revived(scenario,monkeypatch):
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def commit_then_fail(*a,**kw):
        original(*a,**kw)
        raise RuntimeError('synthetic crash after local insert')
    monkeypatch.setattr(service,'receive',commit_then_fail)
    assert worker().poll_once()==1 and len(rows())==1
    record=mod.load_receipt(root,call_.receipt_id(account))
    with store._connection:
        store._connection.execute('UPDATE messages SET deleted_at=99')
    monkeypatch.setattr(service,'receive',original)
    assert worker().poll_once()==0 and len(calls)==1
    assert store._connection.execute('SELECT deleted_at FROM messages').fetchone()[0]==99
    assert mod.load_receipt(root,record['call_id']).get('history_event_written') is not True


def test_competing_projection_workers_share_one_atomic_insert(scenario,monkeypatch):
    import threading
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def fail(*a,**kw): raise RuntimeError('synthetic pre-insert failure')
    monkeypatch.setattr(service,'receive',fail)
    assert worker().poll_once()==1 and rows()==[]
    record=mod.load_receipt(root,call_.receipt_id(account))
    second_store=SQLiteUserIOStore(store._path)
    second=UserIOService(second_store,object(),object())
    second_begin=threading.Event()
    first_ready=threading.Event()
    insertion_attempts=[]
    failures=[]
    second_store._connection.set_trace_callback(
        lambda sql:second_begin.set() if sql.strip().upper()=='BEGIN IMMEDIATE' else None)
    second_original=second.receive
    def first_insert(*a,**kw):
        assert store._connection.in_transaction
        insertion_attempts.append('first')
        first_ready.set()
        assert second_begin.wait(5)
        return original(*a,**kw)
    def second_insert(*a,**kw):
        insertion_attempts.append('second')
        return second_original(*a,**kw)
    monkeypatch.setattr(service,'receive',first_insert)
    monkeypatch.setattr(second,'receive',second_insert)
    one=worker()
    two=worker()
    two.service=second
    owned={'id':account,'user_id':store.default_user_id,'credential_ref':'connector:synthetic'}
    def projection(w):
        try:
            w._project_verified_history(record,account=owned,own_user_id=QA_CALLEE,
                                        call=call_,receipt_id=record['call_id'])
        except BaseException as e:
            failures.append(e)
    t1=threading.Thread(target=projection,args=(one,))
    t2=threading.Thread(target=projection,args=(two,))
    try:
        t1.start()
        assert first_ready.wait(5)
        t2.start()
        t1.join(10);t2.join(10)
        assert not t1.is_alive() and not t2.is_alive()
        assert not failures,failures
        assert insertion_attempts==['first'] and len(rows())==1 and len(calls)==1
        assert mod.load_receipt(root,record['call_id'])['history_event_written'] is True
    finally:
        second_store._connection.set_trace_callback(None)
        second_store.close()


def test_pending_projection_does_not_rollback_another_store_transaction(scenario,monkeypatch):
    from universal_userio import semantic_index
    mod,store,service,account,call_,calls,valid,root,worker,rows=scenario
    original=service.receive
    def fail(*a,**kw): raise RuntimeError('synthetic pre-insert failure')
    monkeypatch.setattr(service,'receive',fail)
    assert worker().poll_once()==1 and rows()==[]
    record=mod.load_receipt(root,call_.receipt_id(account))
    monkeypatch.setattr(service,'receive',original)
    semantic_index.initialize(store)
    # This is the real helper used by index_rows, whose caller commits later.
    semantic_index._write_state(store,store.default_user_id,'synthetic-index',
        {'rowid':42,'conversation_id':'synthetic','message_id':'synthetic'},
        1,'synthetic-digest','indexed')
    db=store._connection
    assert db.in_transaction
    assert db.execute('SELECT count(*) FROM search_vector_state_v2').fetchone()[0]==1
    assert worker().poll_once()==0 and len(calls)==1 and rows()==[]
    assert db.in_transaction
    assert db.execute('SELECT count(*) FROM search_vector_state_v2').fetchone()[0]==1
    assert mod.load_receipt(root,record['call_id']).get('history_event_written') is not True
    db.commit()
    assert worker().poll_once()==0 and len(calls)==1 and len(rows())==1
    assert db.execute('SELECT count(*) FROM search_vector_state_v2').fetchone()[0]==1
    assert mod.load_receipt(root,record['call_id'])['history_event_written'] is True
