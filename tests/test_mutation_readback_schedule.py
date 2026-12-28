"""Mutation schedule storage/lease edges; no provider calls."""
import threading

from universal_userio.mutation_readback_schedule import claim_due
from universal_userio.messenger import Messenger
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


def initialize_store(path):
    store = SQLiteUserIOStore(path)
    Messenger(store, UserIOService(store, object(), object()), store.owner())._init_actions()
    return store


def test_empty_initialized_poll_has_no_schema_ddl_or_write_transaction(tmp_path):
    store = initialize_store(tmp_path/'state.sqlite')
    statements = []
    store._connection.set_trace_callback(statements.append)
    try:
        assert claim_due(store, 'worker', 1000)==None
        assert claim_due(store, 'worker', 1005)==None
        assert statements
        assert not any(sql.lstrip().upper().startswith(
            ('BEGIN','CREATE','INSERT','UPDATE','DELETE','REPLACE','ALTER','DROP'))
            for sql in statements), statements
    finally:
        store._connection.set_trace_callback(None)
        store.close()


def seed_pending(store, action='one'):
    user=store.owner().user_id
    with store._connection:
        store._connection.execute(
            "INSERT INTO messenger_actions(user_id,id,request_id,envelope,hash,status,created_at) "
            "VALUES (?,?,?,?,?,'sending',?)",(user,action,action,'{}','hash',1))
        store._connection.execute(
            "INSERT INTO messenger_mutation_readback(user_id,action_id,state) VALUES (?,?,'pending')",
            (user,action))
    return user


def test_two_processes_see_same_due_row_but_only_one_acquires(tmp_path,monkeypatch):
    from universal_userio import mutation_readback_schedule as schedule
    path=tmp_path/'state.sqlite'
    stores=[initialize_store(path),initialize_store(path)]
    user=seed_pending(stores[0])
    barrier=threading.Barrier(2,timeout=5)
    original=schedule._due_row
    local=threading.local()
    observed=[]
    errors=[]
    claimed=[]

    def synchronized_plain_read(connection,now):
        row=original(connection,now)
        if not getattr(local,'checked',False):
            local.checked=True
            assert not connection.in_transaction
            assert row['action_id']=='one'
            observed.append(row['action_id'])
            barrier.wait()
        return row

    monkeypatch.setattr(schedule,'_due_row',synchronized_plain_read)
    def worker(i):
        try:
            claimed.append(schedule.claim_due(stores[i],str(i),1000))
        except BaseException as e:
            errors.append(e)
    threads=[threading.Thread(target=worker,args=(i,)) for i in range(2)]
    try:
        for thread in threads: thread.start()
        for thread in threads: thread.join(10)
        assert not any(t.is_alive() for t in threads)
        assert not errors,errors
        assert observed==['one','one']
        winners=[r for r in claimed if r is not None]
        assert len(winners)==1 and winners[0]['user_id']==user
        assert stores[0]._connection.execute(
            "SELECT count(*) FROM messenger_mutation_readback_schedule WHERE action_id='one' "
            "AND lease_until>1000").fetchone()[0]==1
    finally:
        for store in stores: store.close()


def test_old_journal_schema_is_migrated_once_without_losing_pending_row(tmp_path):
    path=tmp_path/'state.sqlite'
    store=initialize_store(path)
    user=seed_pending(store)
    with store._connection:
        store._connection.execute("DROP TABLE messenger_mutation_readback_schedule")
        store._connection.execute("DROP INDEX mutation_readback_pending")
    assert claim_due(store,'old-journal',1000)['user_id']==user
    store.close()
    reopened=SQLiteUserIOStore(path)
    statements=[]
    reopened._connection.set_trace_callback(statements.append)
    try:
        # Original pending row is still fenced by the old worker's lease.
        assert claim_due(reopened,'another-worker',1001) is None
        assert not any(sql.lstrip().upper().startswith(('BEGIN','CREATE')) for sql in statements)
        assert reopened._connection.execute(
            "SELECT state FROM messenger_mutation_readback WHERE user_id=? AND action_id='one'",
            (user,)).fetchone()[0]=='pending'
    finally:
        reopened.close()
