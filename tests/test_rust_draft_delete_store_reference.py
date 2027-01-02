"""Exact existing draft deletion and Rust SQL, disposable fictional SQLite only."""
import sqlite3
from pathlib import Path
import pytest
from test_rust_draft_delete_contract_reference import fixture,delete,count

NATIVE=Path(__file__).resolve().parents[1]/"rust/userio-read-store"


def translated(db):
    select=(NATIVE/"src/draft_delete_store_select.sql").read_text()
    remove=(NATIVE/"src/draft_delete_store_delete.sql").read_text()
    db.execute("BEGIN")
    try:
        row=db.execute(select,("owner-a","fixture-draft")).fetchone()
        if row is None:
            db.commit()
            return False
        if row["status"] in ("approved","sending","delivery_unknown"):
            raise ValueError("approved drafts are immutable receipts")
        if db.execute(remove,("owner-a","fixture-draft")).rowcount!=1:
            raise ValueError("draft changed during deletion")
        db.commit()
        return True
    except Exception:
        db.rollback()
        raise


def snapshot(db):
    return [tuple(x) for x in db.execute("SELECT * FROM drafts ORDER BY user_id,id")]


def test_direct_delete_store_status_scope_and_repeat():
    for status in (None,"proposed","rejected","legacy-other","approved","sending","delivery_unknown"):
        a,b=fixture(status),fixture(status)
        try:
            blocked=status in {"approved","sending","delivery_unknown"}
            for db,fn in [(a,delete),(b,translated)]:
                if blocked:
                    with pytest.raises(ValueError,match="approved drafts are immutable receipts"):
                        fn(db)
                else:
                    assert fn(db)==(status is not None)
                    assert fn(db) is False
                assert count(db,"owner-b")==1
                assert db.execute("SELECT COUNT(*) FROM drafts WHERE user_id='owner-a' AND id='old-other'").fetchone()[0]==1
                assert not db.in_transaction
            assert snapshot(a)==snapshot(b)
        finally:
            a.close();b.close()


def test_direct_delete_store_cas_and_commit_failure():
    for trigger,error in [
        ("CREATE TRIGGER fixture_race BEFORE DELETE ON drafts WHEN old.user_id='owner-a' AND old.id='fixture-draft' BEGIN SELECT RAISE(IGNORE); END",ValueError),
        ("CREATE TRIGGER fixture_defer AFTER DELETE ON drafts WHEN old.user_id='owner-a' AND old.id='fixture-draft' BEGIN INSERT INTO fixture_child VALUES (999); END",sqlite3.IntegrityError),
    ]:
        for fn in (delete,translated):
            db=fixture("proposed")
            try:
                db.execute(trigger)
                before=snapshot(db)
                with pytest.raises(error):
                    fn(db)
                assert snapshot(db)==before
                assert not db.in_transaction
            finally:
                db.close()
