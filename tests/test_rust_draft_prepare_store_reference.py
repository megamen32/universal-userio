"""Legacy plain draft prepare parity, disposable synthetic SQLite only."""
import sqlite3
from pathlib import Path
import pytest
from test_rust_draft_prepare_storage_reference import build, OWNER, ID

NATIVE = Path(__file__).resolve().parents[1] / "rust/userio-read-store"


def _sql(name):
    return (NATIVE / "src" / name).read_text()


def native_sql_prepare(db):
    """Exercise exact checked-in native SQL, not a Rust execution claim."""
    db.execute("BEGIN IMMEDIATE")
    try:
        binding = db.execute(_sql("draft_prepare_store_binding.sql"), (OWNER, "fixture-chat")).fetchone()
        if binding is None or tuple(binding) != ("fixture-account", "fixture"):
            raise LookupError("conversation binding")
        read = _sql("draft_prepare_store_select.sql")
        row = db.execute(read, (OWNER, ID)).fetchone()
        if row is None:
            if db.execute(_sql("draft_add_text_insert.sql"),
                          (OWNER, ID, "fixture-chat", "fictional text", 123.0)).rowcount != 1:
                raise RuntimeError("insert changed")
            row = db.execute(read, (OWNER, ID)).fetchone()
        import json
        if json.loads(row["media_ids"]) != []:
            raise ValueError("draft_media_conflict")
        if row["body"] != "fictional text" or row["conversation_id"] != "fixture-chat":
            raise ValueError("Этот запрос уже относится к другому сообщению")
        if row["status"] == "sending":
            raise RuntimeError("inflight")
        db.commit()
        return row["status"], row["outbox_receipt"] or ""
    except Exception:
        db.rollback()
        raise


def snapshot(db):
    return [tuple(row) for row in db.execute(
        "SELECT user_id,id,conversation_id,body,status,outbox_receipt,media_ids FROM drafts ORDER BY user_id,id")]


def test_native_sql_plain_prepare_retry_and_preserved_receipt():
    with sqlite3.connect(":memory:") as legacy, sqlite3.connect(":memory:") as native:
        original = build(legacy)
        build(native)
        for db in (legacy, native):
            db.execute("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at) VALUES ('foreign',?,'other','foreign body','approved',1)", (ID,))
            db.commit()
        assert original().status == native_sql_prepare(native)[0] == "proposed"
        assert original().status == native_sql_prepare(native)[0] == "proposed"
        assert snapshot(legacy) == snapshot(native)
        for db in (legacy, native):
            db.execute("UPDATE drafts SET status='approved', outbox_receipt='fixture-receipt' WHERE user_id=?", (OWNER,))
            db.commit()
        old = original()
        assert (old.status, old.receipt) == native_sql_prepare(native) == ("approved", "fixture-receipt")
        assert snapshot(legacy) == snapshot(native)


@pytest.mark.parametrize("column,value,error", [
    ("body", "other fictional text", "Этот запрос уже относится к другому сообщению"),
    ("conversation_id", "other-fictional-chat", "Этот запрос уже относится к другому сообщению"),
    ("media_ids", '["fictional-file"]', "draft_media_conflict"),
])
def test_native_sql_conflict_no_write(column, value, error):
    with sqlite3.connect(":memory:") as legacy, sqlite3.connect(":memory:") as native:
        original = build(legacy)
        build(native)
        original()
        native_sql_prepare(native)
        for db in (legacy, native):
            db.execute(f"UPDATE drafts SET {column}=? WHERE user_id=?", (value, OWNER))
            db.commit()
        before = snapshot(native)
        with pytest.raises(ValueError, match=error):
            original()
        with pytest.raises(ValueError, match=error):
            native_sql_prepare(native)
        assert before == snapshot(native) == snapshot(legacy)


def test_native_sql_commit_failure_rolls_back():
    with sqlite3.connect(":memory:") as native:
        build(native)
        native.executescript("""CREATE TABLE parent(id INTEGER PRIMARY KEY);
            CREATE TABLE deferred(child INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED);
            CREATE TRIGGER fail_commit AFTER INSERT ON drafts BEGIN INSERT INTO deferred VALUES (1); END;""")
        with pytest.raises(sqlite3.IntegrityError):
            native_sql_prepare(native)
        assert snapshot(native) == []
        assert not native.in_transaction
