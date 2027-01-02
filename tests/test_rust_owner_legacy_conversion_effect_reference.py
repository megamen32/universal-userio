from pathlib import Path
import sqlite3

RUST=Path(__file__).resolve().parents[1]/"rust/userio-read-store/src"

def test_actual_owner_bound_conversion_precedes_additives_and_preserves_rollback():
    parent=(RUST/"ordinary_base_order_observation.rs").read_text()
    assert "fn stage_ordinary_base_with_owner" in parent
    body=parent.split("fn stage_ordinary_base_with_owner",1)[1]
    assert body.index("stage_existing_owner_bootstrap(")<body.index("prepare_legacy_conversion(")<body.index("stage_subset(")<body.index("finish_legacy_conversion(")
    assert "rollback()" in body
    effect=(RUST/"owner_legacy_conversion_effect.rs").read_text()
    assert "EARLIEST_CONFIGURED_QUERY" in effect
    assert "INSERT INTO users" not in effect and "INSERT INTO settings" not in effect

def test_lossless_owner_projection_detects_conflicts_before_source_drop():
    db=sqlite3.connect(":memory:")
    db.executescript("CREATE TABLE legacy_messages(source TEXT,message_id TEXT,body TEXT);CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,body TEXT,PRIMARY KEY(user_id,source,message_id));INSERT INTO legacy_messages VALUES('tg','m','original');INSERT INTO messages VALUES('other','tg','m','other');")
    db.execute("BEGIN")
    db.execute("INSERT OR IGNORE INTO messages SELECT ?,source,message_id,body FROM legacy_messages",("owner",))
    assert db.execute("SELECT COUNT(*) FROM (SELECT ?,source,message_id,body FROM legacy_messages EXCEPT SELECT user_id,source,message_id,body FROM messages WHERE user_id=?)",("owner","owner")).fetchone()==(0,)
    db.execute("UPDATE messages SET body='conflict' WHERE user_id='owner'")
    assert db.execute("SELECT COUNT(*) FROM (SELECT ?,source,message_id,body FROM legacy_messages EXCEPT SELECT user_id,source,message_id,body FROM messages WHERE user_id=?)",("owner","owner")).fetchone()==(1,)
    db.rollback()
    assert db.execute("SELECT body FROM legacy_messages").fetchone()==("original",)
    assert db.execute("SELECT user_id,body FROM messages").fetchall()==[("other","other")]
