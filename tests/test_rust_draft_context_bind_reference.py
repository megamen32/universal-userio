"""Exact existing draft-context binding and Rust SQL, fictional memory only."""
import json
from pathlib import Path
import sqlite3
from threading import RLock

import pytest
from universal_userio.store import SQLiteUserIOStore

NATIVE=Path(__file__).resolve().parents[1] / "rust/userio-read-store"


def fixture():
    store=SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock=RLock()
    db=store._connection=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript((NATIVE/"tests/fixtures/draft_context_bind.sql").read_text())
    return store


def native(store, owner, id_, conversation, snapshot):
    db=store._connection
    select=(NATIVE/"src/draft_context_bind_select.sql").read_text()
    insert=(NATIVE/"src/draft_context_bind_insert.sql").read_text()
    db.execute("BEGIN")
    try:
        row=db.execute(select,(owner,id_)).fetchone()
        if row is None or row["conversation_id"]!=conversation:
            raise KeyError("draft not found in this conversation")
        db.execute(insert,(owner,id_,conversation,json.dumps(snapshot,ensure_ascii=False,separators=(",",":"))))
        db.commit()
    except Exception:
        db.rollback()
        raise


def legacy(store, owner, id_, conversation, snapshot):
    return store.bind_draft_context(id_,conversation_id=conversation,snapshot=snapshot,user_id=owner)


def rows(store):
    return [(r["user_id"],r["draft_id"],r["conversation_id"],json.loads(r["context_json"]))
        for r in store._connection.execute("SELECT * FROM draft_context_snapshots ORDER BY user_id,draft_id")]


def test_context_first_write_scope_and_no_rebinding():
    a,b=fixture(),fixture()
    snapshot={"source":"fictional","message_id":"fixture-id","body":"тест\n\"",
              "received_at":12.5,"fingerprint":"fixture-fingerprint","nested":{"x":[1,False,None]}}
    try:
        for owner,id_,chat,body in [
            ("owner-a","same","chat-a",snapshot),
            ("owner-a","same","chat-a",{"body":"must not overwrite"}),
            ("owner-b","same","chat-b",{"body":"must not overwrite foreign"}),
            ("owner-a","second","chat-a",{"body":"fictional second"}),
        ]:
            assert legacy(a,owner,id_,chat,body) is None
            assert native(b,owner,id_,chat,body) is None
            assert rows(a)==rows(b)
        for owner,id_,chat in [("owner-a","same","chat-b"),("owner-b","second","chat-a"),
                                 ("missing","same","chat-a"),("owner-a","missing","chat-a")]:
            for store,fn in [(a,legacy),(b,native)]:
                before=rows(store)
                with pytest.raises(KeyError,match="draft not found in this conversation"):
                    fn(store,owner,id_,chat,snapshot)
                assert rows(store)==before
        assert rows(a)[0][3]==snapshot
    finally:
        a._connection.close();b._connection.close()


def test_context_insert_failure_rolls_back():
    for factory in (legacy,native):
        store=fixture()
        try:
            db=store._connection
            db.executescript("""CREATE TRIGGER fixture_fail AFTER INSERT ON draft_context_snapshots
                WHEN NEW.user_id='owner-a' BEGIN SELECT RAISE(FAIL,'fictional rollback'); END;""")
            before=rows(store)
            with pytest.raises(sqlite3.IntegrityError):
                factory(store,"owner-a","same","chat-a",{"fictional":1})
            assert rows(store)==before
        finally:
            store._connection.close()
