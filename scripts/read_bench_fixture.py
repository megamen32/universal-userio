"""Synthetic-only fixture support for the local MCP read benchmark."""
from __future__ import annotations

import json
from contextlib import closing
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

from universal_userio.contracts import UserPrincipal
from universal_userio.diagnostic_chats import DiagnosticChats
from universal_userio.messenger import Messenger
from universal_userio.profile_sharing import ProfileSharing

MARKER = "userio_read_bench_fixture_v1"
CALL_ID = "00000000-0000-4000-8000-000000000001"
ACTION_ID = "synthetic-read-bench-action"
SHARE_ID = "share_synthetic_read_bench"
TELEMETRY_EXCLUSIONS = {"userio.meetings.telemost.get": "provider-backed meeting read"}


def require_synthetic(path):
    with closing(sqlite3.connect(Path(path).resolve().as_uri() + "?mode=ro", uri=True)) as db:
        row = db.execute("SELECT value FROM settings WHERE key=?", (MARKER,)).fetchone()
    if row != ("1",):
        raise ValueError("requires a marked synthetic benchmark fixture, never a live database")

def prepare_baseline(path):
    """Remove only the candidate index from an explicitly marked synthetic copy."""
    with closing(sqlite3.connect(Path(path).resolve().as_uri() + "?mode=rw", uri=True)) as db:
        with db:
            try:
                row = db.execute("SELECT value FROM settings WHERE key=?", (MARKER,)).fetchone()
            except sqlite3.OperationalError as error:
                raise ValueError("requires a marked synthetic benchmark fixture, never a live database") from error
            if row != ("1",):
                raise ValueError("requires a marked synthetic benchmark fixture, never a live database")
            db.execute("DROP INDEX IF EXISTS messages_text_coverage_idx")


def complete_db_fixture(store, service):
    """Use durable fixture records rather than reporting cheap not-found as reads."""
    user = store._user(None)
    with store._connection as db:
        db.execute("""INSERT OR IGNORE INTO workspace_events(user_id,source,message_id,conversation_id,eligible,queued_at)
            SELECT m.user_id,m.source,m.message_id,m.conversation_id,
                   CASE WHEN c.conversation_kind='direct' THEN 1 ELSE 0 END,m.received_at
            FROM messages m JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
            WHERE m.direction='incoming' ORDER BY m.received_at,m.rowid""")
        db.execute("""INSERT OR IGNORE INTO workspace_claims(user_id,event_seq,worker_id,lease_token_hash,status,
            lease_expires_at,attempts,claimed_at,updated_at,completed_at,last_error)
            SELECT user_id,MIN(seq),'fixture-worker','synthetic','done',0,1,1,2,2,''
            FROM workspace_events GROUP BY user_id,conversation_id""")
        db.execute("""INSERT INTO workspace_claim_log(user_id,event_seq,worker_id,action,at,detail)
            SELECT c.user_id,c.event_seq,c.worker_id,'completed',2,'synthetic'
            FROM workspace_claims c WHERE NOT EXISTS (SELECT 1 FROM workspace_claim_log l
            WHERE l.user_id=c.user_id AND l.event_seq=c.event_seq)""")
    messenger = Messenger(store, service, UserPrincipal(user, "fixture", "owner"))
    messenger._init_actions()
    with store._connection as db:
        envelope = {"account_ref": "sms", "action": "reply", "payload": {"text": "synthetic"}}
        db.execute("INSERT OR IGNORE INTO messenger_actions VALUES(?,?,?,?,?,?,?,?)",
                   (user, ACTION_ID, ACTION_ID, json.dumps(envelope), "synthetic", "proposed", 1, ""))
    DiagnosticChats(store).create(user_id=user, request_id="synthetic-bench-diagnostic", title="Synthetic diagnostic")
    # Persist a fictional existing grant/audit, without creating any provider folder or share.
    ProfileSharing(store, service)
    grantee = store._connection.execute("SELECT id FROM users WHERE username='synthetic-bench-grantee'").fetchone()
    grantee_id = str(grantee[0]) if grantee else store.register_user("synthetic-bench-grantee", "fictional-password-123").user_id
    with store._connection as db:
        db.execute("INSERT OR IGNORE INTO profile_shares VALUES(?,?,?,?,?,?,?,NULL)",
                   (SHARE_ID, user, grantee_id, "telegram:synthetic", 2, '["12345"]', 1))
        db.execute("""INSERT INTO profile_share_audit(share_id,actor_id,operation,outcome,at)
            SELECT ?,?,'create','ok',1 WHERE NOT EXISTS (SELECT 1 FROM profile_share_audit WHERE share_id=?)""",
                   (SHARE_ID, user, SHARE_ID))
    with store._connection as db:
        db.execute("INSERT OR REPLACE INTO settings(key,value) VALUES (?,?)", (MARKER,"1"))


def local_call_receipts(service):
    """Terminal call records only: no admission, worker, transport, or send."""
    from universal_userio.matrix_calls import MatrixCalls
    from universal_userio.telegram_calls import TelegramCalls
    from universal_userio.dion_calls import DionCalls
    temporary = TemporaryDirectory(prefix="userio-synthetic-read-bench-")
    user = service._store._user(None)
    for name, cls in (("matrix", MatrixCalls), ("telegram", TelegramCalls), ("dion", DionCalls)):
        root = Path(temporary.name) / name
        folder = root / CALL_ID
        folder.mkdir(parents=True, mode=0o700)
        record = {"call_id": CALL_ID, "user_id": user, "owner_user_id": user,
                  "status": "ended", "created_at": 1, "ended_at": 2}
        (folder / "call.json").write_text(json.dumps(record))
        setattr(service, f"_{name}_calls", cls(service, root=root))
    return temporary


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description="Prepare copies of marked synthetic baseline databases.")
    parser.add_argument("command", choices=["prepare-baseline"])
    parser.add_argument("copies", nargs="+", type=Path)
    args = parser.parse_args()
    for copy in args.copies:
        require_synthetic(copy)
    for copy in args.copies:
        prepare_baseline(copy)
