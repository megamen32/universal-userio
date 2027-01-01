"""Exact legacy stored message and MCP envelope with a synthetic poll SQL row.

The additive proposed table is fixture-only. Existing Python message read
does not persist or project poll results by itself.
"""
import json
from pathlib import Path
import sqlite3
from universal_userio.store import SQLiteUserIOStore
from test_poll_observation_sql_fixture import SCHEMA, seed, insert, read, SCOPE
from test_rust_poll_message_field_reference import actual_envelope

ROOT = Path(__file__).resolve().parents[1]
EXPECTED = json.loads((ROOT / "rust/userio-read-store/tests/fixtures/poll_message_snapshot.json").read_text())


def test_legacy_message_and_proposed_poll_in_same_disposable_read_snapshot():
    store = SQLiteUserIOStore(":memory:")
    db = store._connection
    scope = {**SCOPE,"peer_id":"synthetic-group"}
    try:
        seed(db,scope)
        db.execute("""UPDATE messages SET sender='fixture',body='body',direction='incoming',
                   provider_read=0,provider_reply_to='',provider_thread_id=''
                   WHERE user_id=? AND message_id=?""",(scope["user_id"],scope["message_id"]))
        db.executescript(SCHEMA)
        db.commit()
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        before=store.message(scope["message_id"],source="telegram",user_id=scope["user_id"])
        assert "poll" not in before and read(db,scope) is None
        assert actual_envelope(None,stored_record=before)["message"] == before
        db.commit()
        db.execute("PRAGMA query_only=OFF")
        insert(db,scope,EXPECTED["message"]["poll"],observed_at=1700000090)
        db.commit()
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        message=store.message(scope["message_id"],source="telegram",user_id=scope["user_id"])
        poll=read(db,scope)
        assert poll["message_at"]==message["received_at"]
        envelope=actual_envelope(poll["poll"],stored_record=message)
        assert envelope == EXPECTED
        assert "poll" not in message
        try:
            db.execute("UPDATE messages SET body='forbidden'")
            assert False, "read-only fixture allowed write"
        except sqlite3.OperationalError:
            pass
        db.commit()
    finally:
        store.close()
