"""Print the query plans guarded by the read-answer-time benchmark."""
from __future__ import annotations

import sqlite3
import sys
from pathlib import Path


def main(path: str) -> None:
    db = sqlite3.connect(Path(path).resolve().as_uri() + "?mode=ro", uri=True)
    user, conversation = db.execute("SELECT user_id,conversation_id FROM messages GROUP BY user_id,conversation_id ORDER BY count(*) DESC LIMIT 1").fetchone()
    account = db.execute("""SELECT c.user_id,c.source,c.account_ref
        FROM conversations c WHERE c.account_ref != '' AND EXISTS (
            SELECT 1 FROM messages m WHERE m.user_id=c.user_id AND m.conversation_id=c.id
                                      AND m.source=c.source)
        ORDER BY c.user_id,c.source,c.account_ref LIMIT 1""").fetchone()
    if account is None:
        raise ValueError("expected an account-scoped conversation in the synthetic fixture")
    account_user, source, account_ref = account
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
            SELECT MAX(m.received_at) AS latest FROM messages m
            JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
            WHERE m.user_id=? AND m.source=? AND (?='' OR c.account_ref=?)
        """,
    }
    params = {
        "latest conversation message": (user, conversation),
        "text coverage": (user,),
        "search document by live message": (1,),
        "account freshness": (account_user, source, account_ref, account_ref),
    }
    for label, sql in queries.items():
        plan = list(db.execute("EXPLAIN QUERY PLAN " + sql, params[label]))
        print(label)
        for row in plan:
            print("  " + " | ".join(str(value) for value in row))
    db.close()


if __name__ == "__main__":
    main(sys.argv[1])
