from universal_userio.store import (
    SQLITE_JOURNAL_SIZE_LIMIT_BYTES,
    SQLITE_WAL_AUTOCHECKPOINT_PAGES,
    SQLiteUserIOStore,
)


def test_sqlite_wal_policy_is_explicit_and_bounded(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    connection = store._connection

    assert connection.execute("PRAGMA journal_mode").fetchone()[0] == "wal"
    assert connection.execute("PRAGMA busy_timeout").fetchone()[0] >= 30_000
    assert connection.execute("PRAGMA wal_autocheckpoint").fetchone()[0] == (
        SQLITE_WAL_AUTOCHECKPOINT_PAGES
    )
    assert connection.execute("PRAGMA journal_size_limit").fetchone()[0] == (
        SQLITE_JOURNAL_SIZE_LIMIT_BYTES
    )
    busy, frames, checkpointed = store.checkpoint_wal()
    assert busy == 0
    assert checkpointed == frames
    assert store.checkpoint_wal("TRUNCATE") == (0, 0, 0)
    store._connection.close()
