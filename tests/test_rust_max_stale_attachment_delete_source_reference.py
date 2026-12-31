import ast
import re
import sqlite3
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
LEGACY=ROOT/"src/universal_userio/store.py"
SOURCE=ROOT/"rust/userio-read-store/src/max_stale_attachment_delete_source.rs"


def statements(count):
    fn=next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
            if isinstance(n,ast.FunctionDef) and n.name=="ingest")
    sql=next(n.args[0] for n in ast.walk(fn)
             if isinstance(n,ast.Call) and isinstance(n.func,ast.Attribute)
             and n.func.attr=="execute" and n.args and isinstance(n.args[0],ast.JoinedStr)
             and "DELETE FROM message_attachments WHERE user_id=? AND source='max'" in ast.unparse(n.args[0]))
    placeholders=",".join("?" for _ in range(count))
    legacy=eval(compile(ast.Expression(sql),str(LEGACY),"eval"),{"placeholders":placeholders})
    native=SOURCE.read_text()
    prefix=re.search(r'const MAX_STALE_DELETE_PREFIX:\s*&str\s*=\s*"([^"]*)";',native).group(1)
    suffix=re.search(r'const MAX_STALE_DELETE_SUFFIX:\s*&str\s*=\s*"([^"]*)";',native).group(1)
    return legacy,prefix+placeholders+suffix


def test_exact_predicates_and_placeholder_count():
    for count in (1,2,7):
        legacy,native=statements(count)
        assert legacy==native
        assert native.count("?")==count+2


def exercise(statement):
    db=sqlite3.connect(":memory:")
    db.executescript("""CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,PRIMARY KEY(user_id,source,message_id,idx));
      INSERT INTO message_attachments VALUES
      ('fictional-owner-a','max','fictional-message',1),('fictional-owner-a','max','fictional-message',3),('fictional-owner-a','max','fictional-message',7),
      ('fictional-owner-b','max','fictional-message',1),('fictional-owner-a','local','fictional-message',1),('fictional-owner-a','max','other-message',1);""")
    try:
        db.execute("BEGIN")
        removed=db.execute(statement,("fictional-owner-a","fictional-message",1,3)).rowcount
        remaining=db.execute("SELECT user_id,source,message_id,idx FROM message_attachments ORDER BY user_id,source,message_id,idx").fetchall()
        db.rollback()
        return removed,remaining,db.execute("SELECT COUNT(*) FROM message_attachments").fetchone()[0]
    finally:
        db.close()


def test_fictional_ordinal_scope_and_rollback():
    legacy,native=statements(2)
    expected=(2,[("fictional-owner-a","local","fictional-message",1),("fictional-owner-a","max","fictional-message",7),
                 ("fictional-owner-a","max","other-message",1),("fictional-owner-b","max","fictional-message",1)],6)
    assert exercise(legacy)==expected
    assert exercise(native)==expected
