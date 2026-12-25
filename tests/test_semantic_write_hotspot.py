"""Focused regression tests for semantic derived-state write amplification."""

from __future__ import annotations

from universal_userio.semantic_index import _write_state, initialize
from universal_userio.store import SQLiteUserIOStore


def _message_row(store: SQLiteUserIOStore):
    store._connection.execute(
        """INSERT INTO messages(
            user_id, conversation_id, message_id, source, sender, body,
            received_at
        ) VALUES (?, ?, ?, ?, ?, ?, ?)
        """,
        ("owner", "conversation", "message", "test", "sender", "body", 1.0),
    )
    store._connection.commit()
    return store._connection.execute(
        "SELECT rowid, conversation_id, message_id FROM messages WHERE message_id='message'"
    ).fetchone()


def test_identical_state_write_is_skipped_but_progress_updates_timestamp(tmp_path, monkeypatch):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    initialize(store)
    row = _message_row(store)
    monkeypatch.setattr("universal_userio.semantic_index.time.time", lambda: 100.0)

    _write_state(store, "owner", "fixture-fingerprint", row, 2, "digest", "partial", "waiting")
    first = store._connection.execute(
        "SELECT body_sha256, chunks, state, error, updated_at FROM search_vector_state_v2"
    ).fetchone()
    changes = store._connection.total_changes

    monkeypatch.setattr("universal_userio.semantic_index.time.time", lambda: 200.0)
    _write_state(store, "owner", "fixture-fingerprint", row, 2, "digest", "partial", "waiting")
    second = store._connection.execute(
        "SELECT body_sha256, chunks, state, error, updated_at FROM search_vector_state_v2"
    ).fetchone()

    assert tuple(second) == tuple(first)
    assert store._connection.total_changes == changes

    _write_state(store, "owner", "fixture-fingerprint", row, 3, "digest", "indexed")
    progressed = store._connection.execute(
        "SELECT chunks, state, error, updated_at FROM search_vector_state_v2"
    ).fetchone()
    assert tuple(progressed) == (3, "indexed", "", 200.0)
    assert store._connection.total_changes == changes + 1
