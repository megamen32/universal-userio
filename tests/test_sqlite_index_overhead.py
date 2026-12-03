from universal_userio.store import SQLiteUserIOStore


def _index_names(connection, table):
    return {str(row["name"]) for row in connection.execute(f"PRAGMA index_list({table})")}


def _index_columns(connection, index_name):
    return tuple(
        str(row["name"])
        for row in connection.execute(f'PRAGMA index_info("{index_name}")')
    )


def test_redundant_indexes_are_absent_and_constraint_indexes_cover_queries(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    connection = store._connection

    attachment_indexes = _index_names(connection, "message_attachments")
    assert "message_attachments_msg_idx" not in attachment_indexes
    attachment_plan = connection.execute(
        "EXPLAIN QUERY PLAN "
        "SELECT * FROM message_attachments "
        "WHERE user_id=? AND source=? AND message_id=?",
        ("user", "telegram", "message"),
    ).fetchone()[3]
    assert "sqlite_autoindex_message_attachments_1" in attachment_plan
    assert _index_columns(connection, "sqlite_autoindex_message_attachments_1") == (
        "user_id",
        "source",
        "message_id",
        "idx",
    )

    visitor_indexes = _index_names(connection, "visitor_sessions")
    assert "visitor_sessions_user_idx" not in visitor_indexes
    visitor_plan = connection.execute(
        "EXPLAIN QUERY PLAN "
        "SELECT * FROM visitor_sessions WHERE user_id=?",
        ("user",),
    ).fetchone()[3]
    assert "sqlite_autoindex_visitor_sessions_2" in visitor_plan
    assert _index_columns(connection, "sqlite_autoindex_visitor_sessions_2") == ("user_id",)


def test_existing_redundant_indexes_are_removed_once_by_schema_migration(tmp_path):
    path = tmp_path / "legacy.sqlite3"
    store = SQLiteUserIOStore(path)
    with store._connection:
        store._connection.execute("DROP INDEX IF EXISTS message_attachments_msg_idx")
        store._connection.execute("DROP INDEX IF EXISTS visitor_sessions_user_idx")
        store._connection.execute(
            "CREATE INDEX message_attachments_msg_idx "
            "ON message_attachments(user_id,source,message_id)"
        )
        store._connection.execute(
            "CREATE INDEX visitor_sessions_user_idx ON visitor_sessions(user_id)"
        )
        store._connection.execute("PRAGMA user_version=0")
    store._connection.close()

    migrated = SQLiteUserIOStore(path)
    assert "message_attachments_msg_idx" not in _index_names(
        migrated._connection, "message_attachments"
    )
    assert "visitor_sessions_user_idx" not in _index_names(
        migrated._connection, "visitor_sessions"
    )
    assert migrated._connection.execute("PRAGMA user_version").fetchone()[0] >= 1
    migrated._connection.close()
