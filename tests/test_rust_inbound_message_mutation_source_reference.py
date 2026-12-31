import ast
import sqlite3
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = ROOT / "src/universal_userio/store.py"
SOURCE = ROOT / "rust/userio-read-store/src/inbound_message_mutation_source.rs"
SCHEMA = """CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,sender TEXT NOT NULL,body TEXT NOT NULL,direction TEXT NOT NULL,received_at REAL NOT NULL,
    sender_is_bot INTEGER NOT NULL,edited_at REAL,provider_read INTEGER,outbox_receipt TEXT NOT NULL,
    provider_reply_to TEXT,provider_thread_id TEXT,PRIMARY KEY(user_id,source,message_id))"""


def statements():
    fn = next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
              if isinstance(n, ast.FunctionDef) and n.name == "ingest")
    literals = [n.args[0].value for n in ast.walk(fn)
                if isinstance(n, ast.Call) and isinstance(n.func, ast.Attribute)
                and n.func.attr == "execute" and n.args and isinstance(n.args[0], ast.Constant)
                and isinstance(n.args[0].value, str)]
    insert = next(sql for sql in literals if "INSERT OR IGNORE INTO messages" in sql)
    update = next(sql for sql in literals if "UPDATE messages SET direction=?,received_at=?,provider_read=?" in sql)
    native = SOURCE.read_text()
    ni = re.search(r'const INSERT_MESSAGE:\s*&str\s*=\s*"([^"]*)";',native).group(1)
    nu = re.search(r'const UPDATE_MESSAGE_METADATA:\s*&str\s*=\s*"([^"]*)";',native).group(1)
    return (insert,update),(ni,nu)


def test_statement_field_order_and_exact_scope_match_legacy():
    legacy,native=statements()
    assert [" ".join(s.split()) for s in legacy]==[" ".join(s.split()) for s in native]


def exercise(insert, update):
    db=sqlite3.connect(":memory:")
    db.execute(SCHEMA)
    try:
        db.execute("BEGIN")
        insert_counts=[]
        for owner,source,conversation in [
            ("fictional-owner-a","local","first"),("fictional-owner-a","local","first"),
            ("fictional-owner-a","local","unrelated"),("fictional-owner-b","local","first"),
            ("fictional-owner-a","other","first"),
        ]:
            insert_counts.append(db.execute(insert,(owner,source,"fictional-key",conversation,"fictional-sender","",
                "incoming",10.0,0,None,None,"",None,None)).rowcount)
        update_counts=[]
        for conversation in ("unrelated","first"):
            update_counts.append(db.execute(update,("outgoing",12.5,1,1,13.0,"fictional-reply","fictional-thread",
                "fictional-owner-a","local","fictional-key",conversation)).rowcount)
        # Observe metadata only; the fixed body placeholder was empty and is never read.
        rows=db.execute("SELECT user_id,source,conversation_id,direction,received_at,provider_read,sender_is_bot,edited_at,provider_reply_to,provider_thread_id FROM messages ORDER BY user_id,source").fetchall()
        db.rollback()
        return insert_counts,update_counts,rows,db.execute("SELECT COUNT(*) FROM messages").fetchone()[0]
    finally:
        db.close()


def test_duplicate_ignore_exact_update_scope_and_rollback():
    legacy,native=statements()
    expected=([1,0,0,1,1],[0,1],[
        ("fictional-owner-a","local","first","outgoing",12.5,1,1,13.0,"fictional-reply","fictional-thread"),
        ("fictional-owner-a","other","first","incoming",10.0,None,0,None,None,None),
        ("fictional-owner-b","local","first","incoming",10.0,None,0,None,None,None),
    ],0)
    assert exercise(*legacy)==expected
    assert exercise(*native)==expected
