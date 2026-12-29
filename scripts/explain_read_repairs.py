"""Print the query plans guarded by the read-answer-time benchmark."""
from __future__ import annotations

import sqlite3
import sys
from pathlib import Path


def main(path: str) -> None:
    db = sqlite3.connect(Path(path))
    queries = {
        "latest conversation message": """
            SELECT message_id FROM messages INDEXED BY messages_conversation_deleted_idx
            WHERE user_id=? AND conversation_id=? AND deleted_at IS NULL
            ORDER BY received_at DESC LIMIT 1
        """,
        "text coverage": """
            SELECT COUNT(*) FROM messages INDEXED BY messages_text_coverage_idx
            WHERE user_id=? AND deleted_at IS NULL
              AND length(trim(coalesce(body,''))) > 0
        """,
        "search document by live message": """
            SELECT id FROM search_documents WHERE message_rowid=?
        """,
        "account freshness grouping": """
            SELECT user_id,source,MAX(received_at) AS last_at
            FROM messages GROUP BY user_id,source
        """,
    }
    params = {
        "latest conversation message": ("user_owner", "missing"),
        "text coverage": ("user_owner",),
        "search document by live message": (1,),
        "account freshness grouping": (),
    }
    for label, sql in queries.items():
        plan = list(db.execute("EXPLAIN QUERY PLAN " + sql, params[label]))
        print(label)
        for row in plan:
            print("  " + " | ".join(str(value) for value in row))


if __name__ == "__main__":
    main(sys.argv[1])
