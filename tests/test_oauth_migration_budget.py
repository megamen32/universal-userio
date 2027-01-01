"""A large synthetic pre-family auth database: scope, bounded work and repeat opens."""
import sqlite3
import time

from universal_userio.oauth_connections import ensure_schema

TOKENS = 9300
SESSIONS = 74000


def legacy_database(db):
    db.executescript("""
        CREATE TABLE api_tokens (
            id TEXT PRIMARY KEY, user_id TEXT NOT NULL, token_hash BLOB UNIQUE NOT NULL,
            created_at REAL NOT NULL, revoked_at REAL, kind TEXT NOT NULL,
            token_type TEXT NOT NULL, expires_at REAL, oauth_client_id TEXT, scope TEXT,
            name TEXT NOT NULL DEFAULT '', hidden_chats TEXT
        );
        CREATE INDEX api_tokens_user_idx ON api_tokens(user_id,revoked_at);
        CREATE TABLE oauth_sessions (
            session_hash BLOB PRIMARY KEY, user_id TEXT NOT NULL, expires_at REAL NOT NULL
        );
        CREATE TABLE web_session_tickets (
            ticket_hash BLOB PRIMARY KEY, user_id TEXT NOT NULL, audience TEXT NOT NULL,
            code_challenge TEXT NOT NULL, expires_at REAL NOT NULL
        );
    """)
    # Two synthetic owners share the client names; each has separate grants.
    db.executemany("INSERT INTO api_tokens VALUES (?,?,?,?,?,?,?,?,?,?,?,?)", (
        (str(i), f"user-{(i // 2) % 2}", i.to_bytes(8, "big"), 1, None, "oauth",
         "access" if i % 2 == 0 else "refresh", 9999999999,
         f"client-{i // 4}", "userio", "", '["restricted"]' if i == 0 else None)
        for i in range(TOKENS)
    ))
    db.executemany("INSERT INTO oauth_sessions VALUES (?,?,?)", (
        (i.to_bytes(8, "big"), f"user-{i % 2}", 9999999999) for i in range(SESSIONS)
    ))
    db.commit()


def migrate(db):
    ticks = [0]
    def progress():
        ticks[0] += 1
        return 0
    db.set_progress_handler(progress, 1000)
    started = time.monotonic()
    try:
        with db:
            ensure_schema(db)
    finally:
        db.set_progress_handler(None, 0)
    return ticks[0] * 1000, time.monotonic() - started


def test_large_legacy_oauth_migration_is_bounded_and_one_time(tmp_path):
    path = tmp_path / "synthetic.sqlite"
    db = sqlite3.connect(path)
    db.row_factory = sqlite3.Row
    try:
        legacy_database(db)
        steps, seconds = migrate(db)
        print(f"first migration: {steps} VM steps, {seconds:.4f}s")
        assert steps < 10_000_000  # bounded linear-ish work, not one table scan per owner/client
        assert db.execute("SELECT COUNT(*) FROM oauth_connections").fetchone()[0] == TOKENS // 2
        assert db.execute("SELECT COUNT(*) FROM api_tokens WHERE oauth_connection_id IS NULL").fetchone()[0] == 0
        assert db.execute("""SELECT COUNT(*) FROM api_tokens t JOIN oauth_connections c
            ON c.id=t.oauth_connection_id WHERE c.user_id=t.user_id
            AND c.client_id=t.oauth_client_id AND c.legacy=1 AND c.hidden_chats='[]'""").fetchone()[0] == TOKENS
        assert db.execute("SELECT COUNT(*) FROM api_tokens WHERE hidden_chats='[\"restricted\"]'").fetchone()[0] == 1
        assert db.execute("SELECT COUNT(*) FROM oauth_sessions WHERE source_token_id IS NULL").fetchone()[0] == SESSIONS
        ids = tuple(db.execute("SELECT id,oauth_connection_id FROM api_tokens ORDER BY id"))
    finally:
        db.close()

    db = sqlite3.connect(path)
    db.row_factory = sqlite3.Row
    try:
        steps, seconds = migrate(db)
        print(f"repeat migration: {steps} VM steps, {seconds:.4f}s")
        assert db.total_changes == 0 and not db.in_transaction
        assert steps < 100_000
        assert ids == tuple(db.execute("SELECT id,oauth_connection_id FROM api_tokens ORDER BY id"))
    finally:
        db.close()
