from universal_userio.store import SQLiteUserIOStore


def test_read_answer_indexes_are_available_after_store_init(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "read-plan.sqlite")
    try:
        names = {row[0] for row in store._connection.execute("SELECT name FROM sqlite_master WHERE type='index'")}
        assert "messages_text_coverage_idx" in names
        # The existing conversation-time and UNIQUE document-rowid indexes already
        # serve the two lookup plans. A second index wastes writes and space.
        assert "messages_conversation_deleted_idx" not in names
        assert "search_documents_message_rowid" not in names
        coverage = store._connection.execute(
            "EXPLAIN QUERY PLAN SELECT COUNT(*) FROM messages WHERE user_id=? "
            "AND deleted_at IS NULL AND length(trim(coalesce(body,'')))>0",
            (store._user(None),),
        ).fetchone()[3]
        assert "messages_text_coverage_idx" in coverage
    finally:
        store.close()
