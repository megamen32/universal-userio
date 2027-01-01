"""Print the query plans guarded by the read-answer-time benchmark."""
from __future__ import annotations

import sqlite3
import sys
from pathlib import Path


def main(path: str) -> None:
    db = sqlite3.connect(Path(path).resolve().as_uri() + "?mode=ro", uri=True)
    user, conversation = db.execute("SELECT user_id,conversation_id FROM messages GROUP BY user_id,conversation_id ORDER BY count(*) DESC LIMIT 1").fetchone()
    queries = {
        "latest conversation message": """
            SELECT message_id FROM messages
            WHERE user_id=? AND conversation_id=? AND deleted_at IS NULL
            ORDER BY received_at DESC,rowid DESC LIMIT 1
        """,
        "text coverage": """
            SELECT COUNT(*) FROM messages
            WHERE user_id=? AND deleted_at IS NULL
              AND length(trim(coalesce(body,''))) > 0
        """,
        "search document by live message": """
            SELECT id FROM search_documents WHERE message_rowid=?
        """,
        "account freshness": """
            SELECT MAX(received_at) FROM messages WHERE user_id=? AND source=?
        """,
    }
    params = {
        "latest conversation message": (user, conversation),
        "text coverage": (user,),
        "search document by live message": (1,),
        "account freshness": (user, "sms"),
    }
    for label, sql in queries.items():
        plan = list(db.execute("EXPLAIN QUERY PLAN " + sql, params[label]))
        print(label)
        for row in plan:
            print("  " + " | ".join(str(value) for value in row))
    db.close()


if __name__ == "__main__":
    main(sys.argv[1])
