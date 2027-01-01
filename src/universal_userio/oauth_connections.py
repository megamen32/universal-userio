"""Owner-scoped OAuth grant families and their persistent chat visibility policy."""

import json
import time
import uuid


def create_connection(db, user_id, client_id, *, legacy=False):
    connection_id = "oauth_conn_" + uuid.uuid4().hex
    db.execute(
        "INSERT INTO oauth_connections(id,user_id,client_id,created_at,legacy) VALUES (?,?,?,?,?)",
        (connection_id, user_id, client_id, time.time(), int(legacy)),
    )
    return connection_id


def _schema_ready(db):
    names = {row[0] for row in db.execute(
        "SELECT name FROM sqlite_master WHERE name IN (?, ?, ?)",
        ("oauth_connections", "oauth_legacy_connection_idx", "api_tokens_oauth_connection_idx"),
    )}
    if len(names) != 3:
        return False
    for table, field in (("api_tokens", "oauth_connection_id"),
                         ("oauth_sessions", "source_token_id"),
                         ("web_session_tickets", "source_token_id")):
        if field not in {row["name"] for row in db.execute(f"PRAGMA table_info({table})")}:
            return False
    return db.execute("""SELECT 1 FROM api_tokens WHERE kind='oauth'
        AND oauth_connection_id IS NULL AND oauth_client_id IS NOT NULL LIMIT 1""").fetchone() is None


def ensure_schema(db):
    if _schema_ready(db):
        return
    if not db.in_transaction:
        db.execute("BEGIN IMMEDIATE")
    if _schema_ready(db):
        return
    for table in ("oauth_sessions", "web_session_tickets"):
        if "source_token_id" not in {row["name"] for row in db.execute(f"PRAGMA table_info({table})")}:
            db.execute(f"ALTER TABLE {table} ADD COLUMN source_token_id TEXT")
    if "oauth_connection_id" not in {row["name"] for row in db.execute("PRAGMA table_info(api_tokens)")}:
        db.execute("ALTER TABLE api_tokens ADD COLUMN oauth_connection_id TEXT")
    db.execute("""CREATE TABLE IF NOT EXISTS oauth_connections (
        id TEXT PRIMARY KEY, user_id TEXT NOT NULL, client_id TEXT NOT NULL,
        created_at REAL NOT NULL, legacy INTEGER NOT NULL DEFAULT 0,
        hidden_chats TEXT NOT NULL DEFAULT '[]'
    )""")
    db.execute("CREATE UNIQUE INDEX IF NOT EXISTS oauth_legacy_connection_idx "
               "ON oauth_connections(user_id,client_id) WHERE legacy=1")
    db.execute("CREATE INDEX IF NOT EXISTS api_tokens_oauth_connection_idx "
               "ON api_tokens(oauth_connection_id,token_type,revoked_at,expires_at) WHERE kind='oauth'")
    # Older stores have no trustworthy refresh-family identifier. Preserve
    # their existing owner/client scope, never group different users/clients.
    # Leave each old token's hidden list on that token: old grant membership
    # cannot be reconstructed, so do not spread a restriction to its neighbours.
    # A legacy group with any restriction requires explicit owner selection
    # before refresh, and an ambiguous live group cannot be configured.
    pairs = db.execute("""SELECT DISTINCT user_id,oauth_client_id FROM api_tokens
        WHERE kind='oauth' AND oauth_connection_id IS NULL AND oauth_client_id IS NOT NULL""").fetchall()
    for user_id, client_id in pairs:
        existing = db.execute("""SELECT id FROM oauth_connections
            WHERE user_id=? AND client_id=? AND legacy=1""", (user_id, client_id)).fetchone()
        if existing is None:
            create_connection(db, user_id, client_id, legacy=True)
    # Backfill once using the unique legacy owner/client index. Updating the
    # null-token range separately for every pair scans that range repeatedly.
    db.execute("""UPDATE api_tokens SET oauth_connection_id=(
        SELECT id FROM oauth_connections c
        WHERE c.user_id=api_tokens.user_id AND c.client_id=api_tokens.oauth_client_id AND c.legacy=1)
        WHERE kind='oauth' AND oauth_connection_id IS NULL AND oauth_client_id IS NOT NULL""")


def legacy_restrictions(db, connection_id):
    return bool(db.execute("""SELECT 1 FROM api_tokens
        WHERE kind='oauth' AND oauth_connection_id=?
        AND COALESCE(hidden_chats,'[]') NOT IN ('','[]') LIMIT 1""", (connection_id,)).fetchone())


def connection_identity(principal):
    if principal.read_only:
        return {"ok": False, "error": "read_only_token"}
    if principal.meeting_recorder or principal.messenger_accounts is not None:
        return {"ok": False, "error": "connection_scope_denied"}
    if principal.oauth_connection_id and principal.oauth_client_id:
        return {"ok": True, "kind": "oauth", "connection_id": principal.oauth_connection_id,
                "client_id": principal.oauth_client_id}
    if principal.token_id:
        return {"ok": True, "kind": "personal", "connection_id": principal.token_id}
    return {"ok": False, "error": "personal_or_oauth_connection_required"}


def can_manage(principal):
    return bool(principal and not principal.oauth_connection_id and not principal.delegated_credential and not principal.derived_session and not principal.service_account
                and not principal.read_only and not principal.meeting_recorder
                and principal.messenger_accounts is None and principal.messenger_grants is None
                and not principal.hidden_chats)


def _records(db, user_id, *, connection_id=None):
    rows = db.execute("""SELECT c.id AS connection_id,c.client_id,c.created_at,c.legacy,c.hidden_chats,
        COALESCE(SUM(t.token_type='access'),0) AS active_access,
        COALESCE(SUM(t.token_type='refresh'),0) AS active_refresh
        FROM oauth_connections c LEFT JOIN api_tokens t
          ON t.oauth_connection_id=c.id AND t.user_id=c.user_id AND t.oauth_client_id=c.client_id
          AND t.kind='oauth' AND t.revoked_at IS NULL AND t.expires_at>?
        WHERE c.user_id=? AND (? IS NULL OR c.id=?)
        GROUP BY c.id ORDER BY c.created_at DESC,c.id""",
                      (time.time(), user_id, connection_id, connection_id)).fetchall()
    return [
        dict(row) | {"legacy": bool(row["legacy"]), "hidden_chats": json.loads(row["hidden_chats"]),
                     "legacy_restrictions_present": bool(row["legacy"]) and legacy_restrictions(db, row["connection_id"]),
                     "configurable": bool(row["active_access"] or row["active_refresh"])
                     and (not row["legacy"] or row["active_access"] <= 1 and row["active_refresh"] == 1)}
        for row in rows
    ]


def list_connections(store, user_id):
    with store._lock:
        return _records(store._connection, user_id)


def update_hidden_chats(store, user_id, connection_id, hidden_chats):
    from .personal_tokens import _validated_hidden_chats

    hidden = _validated_hidden_chats(hidden_chats)
    hidden = _validated_hidden_chats([store.resolve_conversation_id(cid, user_id=user_id) for cid in hidden])
    with store._lock, store._connection:
        if not store._connection.in_transaction:
            store._connection.execute("BEGIN IMMEDIATE")
        records = _records(store._connection, user_id, connection_id=connection_id)
        if not records:
            raise KeyError("oauth_connection_not_found")
        if not records[0]["configurable"]:
            raise PermissionError("oauth_connection_ambiguous_or_inactive")
        count = store._connection.execute(
            # Explicit owner selection of the sole active legacy grant makes
            # its identity stable. Later refreshes can retain old access
            # tokens until expiry without becoming ambiguous again.
            "UPDATE oauth_connections SET hidden_chats=?,legacy=0 WHERE id=? AND user_id=?",
            (json.dumps(hidden), connection_id, user_id),
        ).rowcount
        if count != 1:
            raise KeyError("oauth_connection_not_found")
    return {"connection_id": connection_id, "hidden_chats": hidden, "updated": True}
