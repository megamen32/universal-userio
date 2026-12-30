"""Mutation schedule storage/lease edges; no provider calls."""
import threading
from contextlib import contextmanager

import pytest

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


def seed_pending(store, action='one', *, user=None, created_at=1):
    user=store.owner().user_id if user is None else user
    with store._connection:
        store._connection.execute(
            "INSERT INTO messenger_actions(user_id,id,request_id,envelope,hash,status,created_at) "
            "VALUES (?,?,?,?,?,'sending',?)",(user,action,action,'{}','hash',created_at))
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

@pytest.mark.parametrize("change", ["readback", "status", "lease", "due", "none"])
def test_exact_candidate_revalidated_without_claiming_another_snapshot_row(tmp_path, monkeypatch, change):
    store = initialize_store(tmp_path/"race.sqlite")
    user = seed_pending(store, "one")
    seed_pending(store, "two")
    original = store._read_connection
    changed = False

    @contextmanager
    def race_after_read():
        nonlocal changed
        with original() as reader:
            yield reader
        if changed:
            return
        changed = True
        with store._connection:
            if change == "readback":
                store._connection.execute(
                    "UPDATE messenger_mutation_readback SET state='resolved' WHERE user_id=? AND action_id='one'", (user,))
            elif change == "status":
                store._connection.execute(
                    "UPDATE messenger_actions SET status='sent' WHERE user_id=? AND id='one'", (user,))
            elif change == "lease":
                store._connection.execute(
                    "INSERT INTO messenger_mutation_readback_schedule(user_id,action_id,lease_owner,lease_until) "
                    "VALUES (?,'one','other',1100)", (user,))
            elif change == "due":
                store._connection.execute(
                    "INSERT INTO messenger_mutation_readback_schedule(user_id,action_id,next_at) VALUES (?,'one',1100)",
                    (user,))

    statements = []
    store._connection.set_trace_callback(statements.append)
    monkeypatch.setattr(store, "_read_connection", race_after_read)
    try:
        claimed = claim_due(store, "worker", 1000)
        assert changed, "candidate discovery did not use the independent reader"
        # The writer must not repeat the cold sorted candidate scan. It may
        # re-read the exact candidate and acquire only the still-valid lease.
        assert not any("ORDER BY coalesce(s.next_at,0),a.created_at" in sql for sql in statements), statements
        if change == "none":
            assert claimed is not None and claimed["action_id"] == "one"
        else:
            assert claimed is None
            assert not store._connection.execute(
                "SELECT 1 FROM messenger_mutation_readback_schedule WHERE user_id=? "
                "AND lease_owner='worker'", (user,)).fetchone()
        # A newly eligible row is considered in the following snapshot, never
        # substituted for the candidate observed under a now-stale snapshot.
        assert claim_due(store, "worker", 1000)["action_id"] == "two"
    finally:
        store._connection.set_trace_callback(None)
        store.close()

def test_same_action_identifier_in_another_user_is_not_a_stale_claim_substitute(tmp_path, monkeypatch):
    store = initialize_store(tmp_path/"tenant-race.sqlite")
    user = seed_pending(store, "same")
    other = store.register_user("fixture-other", "fixture-password").user_id
    seed_pending(store, "same", user=other, created_at=2)
    original = store._read_connection
    changed = False

    @contextmanager
    def race_after_read():
        nonlocal changed
        with original() as reader:
            yield reader
        if not changed:
            changed = True
            with store._connection:
                store._connection.execute(
                    "UPDATE messenger_mutation_readback SET state='resolved' "
                    "WHERE user_id=? AND action_id='same'", (user,))

    monkeypatch.setattr(store, "_read_connection", race_after_read)
    try:
        assert claim_due(store, "worker", 1000) is None
        assert store._connection.execute(
            "SELECT count(*) FROM messenger_mutation_readback_schedule").fetchone()[0] == 0
        assert claim_due(store, "worker", 1000) == {"user_id":other,"action_id":"same"}
        assert [tuple(row) for row in store._connection.execute(
            "SELECT user_id,action_id,lease_owner FROM messenger_mutation_readback_schedule")] == [
                (other,"same","worker")]
    finally:
        store.close()
