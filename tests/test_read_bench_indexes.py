from __future__ import annotations

from universal_userio.store import SQLiteUserIOStore


def test_read_answer_indexes_are_available_after_store_init(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "read-plan.sqlite")
    names = {row[0] for row in store._connection.execute("SELECT name FROM sqlite_master WHERE type='index'")}
    assert {
        "messages_conversation_deleted_idx",
        "messages_text_coverage_idx",
        "search_documents_message_rowid",
    } <= names
