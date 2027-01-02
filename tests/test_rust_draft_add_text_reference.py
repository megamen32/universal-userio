"""Exact existing add_draft text-only branch and Rust SQL in fictional memory."""
import sqlite3
from pathlib import Path
from threading import RLock
from unittest.mock import patch

import pytest
from universal_userio.contracts import ReplyDraft
from universal_userio.store import SQLiteUserIOStore

NATIVE=Path(__file__).resolve().parents[1]/"rust/userio-read-store"


def fixture():
    store=SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock=RLock()
    db=store._connection=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript((NATIVE/"tests/fixtures/draft_add_text.sql").read_text())
    return store


def legacy(store, owner, id_, chat, body, now):
    with patch("universal_userio.store.time.time",return_value=now):
        return store.add_draft(ReplyDraft(id_,chat,body,"proposed"),user_id=owner)


def native(store, owner, id_, chat, body, now):
    db=store._connection
    resolve=(NATIVE/"src/draft_add_text_alias.sql").read_text()
    insert=(NATIVE/"src/draft_add_text_insert.sql").read_text()
    db.execute("BEGIN")
    try:
        row=db.execute(resolve,(owner,chat)).fetchone()
        db.execute(insert,(owner,id_,row[0] if row else chat,body,now))
        db.commit()
    except Exception:
        db.rollback()
        raise


def rows(store):
    return [tuple(r) for r in store._connection.execute("SELECT * FROM drafts ORDER BY user_id,id")]


def test_text_create_exact_one_hop_owner_and_duplicate():
    a,b=fixture(),fixture()
    try:
        for owner,id_,chat,body,now in [
            ("owner-a","same","old","  fictional text\n",12.5),
            ("owner-a","chain","chain","другой текст",13.0),
            ("owner-a","normal","unalias","fictional text 2",14.0),
            ("owner-b","second","old","fictional second",15.0),
        ]:
            assert legacy(a,owner,id_,chat,body,now) is None
            assert native(b,owner,id_,chat,body,now) is None
            assert rows(a)==rows(b)
        for store,fn in [(a,legacy),(b,native)]:
            before=rows(store)
            with pytest.raises(sqlite3.IntegrityError):
                fn(store,"owner-a","same","old","must not overwrite",44.0)
            assert rows(store)==before
        assert [(r[1],r[2]) for r in rows(a) if r[0]=="owner-a"]==[
            ("chain","old"),("normal","unalias"),("same","canonical")]
    finally:
        a._connection.close();b._connection.close()


def test_text_insert_failure_rolls_back():
    for fn in (legacy,native):
        store=fixture()
        try:
            db=store._connection
            db.executescript("""CREATE TRIGGER fixture_fail AFTER INSERT ON drafts
                  WHEN NEW.user_id='owner-a' BEGIN SELECT RAISE(FAIL,'fictional rollback'); END;""")
            before=rows(store)
            with pytest.raises(sqlite3.IntegrityError):
                fn(store,"owner-a","same","old","fictional",10)
            assert rows(store)==before
        finally:
            store._connection.close()
