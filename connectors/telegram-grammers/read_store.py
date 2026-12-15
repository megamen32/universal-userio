"""Read the canonical UserIO store through its existing projections, without writes."""
import json
import sqlite3
import sys
import threading
from pathlib import Path

from universal_userio.store import SQLiteUserIOStore


class ReadOnlyStore(SQLiteUserIOStore):
    def __init__(self, path):
        self._connection = sqlite3.connect(Path(path).resolve().as_uri() + "?mode=ro", uri=True)
        self._connection.row_factory = sqlite3.Row
        self._connection.execute("PRAGMA query_only=ON")
        self._connection.execute("BEGIN")
        self._lock = threading.RLock()

    def expire_proposed_drafts(self, *, now=None, user_id=None):
        return 0


def read(request):
    store = ReadOnlyStore(request["db"])
    user, account, target = request["user"], request["account"], request["target"]
    conn = store._connection
    valid = conn.execute("SELECT 1 FROM provider_accounts WHERE user_id=? AND id=? AND provider='telegram' AND can_read=1 AND enabled=1", (user, account)).fetchone()
    if not valid:
        return {"error": "forbidden"}
    if "chat_id" in target:
        chat = target["chat_id"]
        valid = conn.execute("SELECT 1 FROM conversations WHERE user_id=? AND id=? AND account_ref=? AND source='telegram'", (user, chat, account)).fetchone()
        return {"chat": store.conversation(chat, user_id=user, text_limit=65536)} if valid else {"error": "not_found"}
    message = target["message_id"]
    rows = conn.execute("""SELECT m.message_id FROM messages m JOIN conversations c
        ON c.user_id=m.user_id AND c.id=m.conversation_id
        WHERE m.user_id=? AND m.source='telegram' AND m.message_id=? AND m.deleted_at IS NULL
        AND c.source='telegram' AND c.account_ref=? LIMIT 2""", (user, message, account)).fetchall()
    if len(rows) != 1:
        return {"error": "not_found" if not rows else "invalid_request"}
    return {"message": store.message(message, source="telegram", user_id=user, text_limit=65536)}


try:
    print(json.dumps(read(json.load(sys.stdin)), ensure_ascii=False))
except Exception:
    print('{"error":"unavailable"}')
