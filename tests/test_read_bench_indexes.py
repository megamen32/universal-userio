from __future__ import annotations

import sqlite3


def test_read_repair_indexes_are_explainable(tmp_path):
    db = sqlite3.connect(tmp_path / "read-plan.sqlite")
    db.executescript("""
        CREATE TABLE messages (
            user_id TEXT, conversation_id TEXT, deleted_at REAL,
            received_at REAL, body TEXT, message_id TEXT
        );
        CREATE TABLE search_documents (id INTEGER PRIMARY KEY, message_rowid INTEGER);
        CREATE INDEX messages_conversation_deleted_idx
          ON messages(user_id,conversation_id,deleted_at,received_at DESC);
        CREATE INDEX messages_text_coverage_idx ON messages(user_id)
          WHERE deleted_at IS NULL AND length(trim(coalesce(body,''))) > 0;
        CREATE INDEX search_documents_message_rowid ON search_documents(message_rowid);
    """)
    plans = [
        db.execute("EXPLAIN QUERY PLAN SELECT message_id FROM messages WHERE user_id=? AND conversation_id=? AND deleted_at IS NULL ORDER BY received_at DESC LIMIT 1", ("u", "c")).fetchall(),
        db.execute("EXPLAIN QUERY PLAN SELECT COUNT(*) FROM messages WHERE user_id=? AND deleted_at IS NULL AND length(trim(coalesce(body,''))) > 0", ("u",)).fetchall(),
        db.execute("EXPLAIN QUERY PLAN SELECT id FROM search_documents WHERE message_rowid=?", (1,)).fetchall(),
    ]
    text = "\n".join(" ".join(map(str, row)) for plan in plans for row in plan)
    assert "messages_conversation_deleted_idx" in text
    assert "messages_text_coverage_idx" in text
    assert "search_documents_message_rowid" in text
