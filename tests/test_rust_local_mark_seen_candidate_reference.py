import ast
import re
import sqlite3
from contextlib import nullcontext
from pathlib import Path
from types import SimpleNamespace

ROOT=Path(__file__).resolve().parents[1]
LEGACY=ROOT/"src/universal_userio/store.py"
SOURCE=ROOT/"rust/userio-read-store/src/local_mark_seen_candidate.rs"


def mock_legacy(rowcount):
    fn=next(n for n in ast.walk(ast.parse(LEGACY.read_text()))
            if isinstance(n,ast.FunctionDef) and n.name=="mark_seen")
    calls=[]
    class MockTransaction:
        def __enter__(self):return self
        def __exit__(self,*_):
            calls.append(("fictional-rollback",))
            return False
        def execute(self,sql,args):
            calls.append((" ".join(sql.split()),args))
            return SimpleNamespace(rowcount=rowcount)
    ns={"time":SimpleNamespace(time=lambda:17.5)}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),str(LEGACY),"exec"),ns)
    store=SimpleNamespace(_lock=nullcontext(),_connection=MockTransaction(),_user=lambda user:user)
    changed=ns[fn.name](store,source="local",message_id="fictional-message",user_id="fictional-owner")
    return changed,calls


def test_exact_statement_and_legacy_changed_is_affected_row_count():
    native=re.search(r'const MARK_SEEN:\s*&str\s*=\s*"([^"]*)";',SOURCE.read_text()).group(1)
    sql=" ".join(native.split())
    assert mock_legacy(1)==(True,[(sql,(17.5,"fictional-owner","local","fictional-message")),("fictional-rollback",)])
    for count in (0,2):
        assert mock_legacy(count)[0] is False
    assert "WHERE user_id=? AND source=? AND message_id=? AND seen_at IS NULL" in sql
    assert all(field not in sql for field in ("conversation_id","direction","deleted_at","provider_read"))


def test_legacy_source_predicate_exact_owner_key_not_other_owner():
    # A fictional metadata predicate check, no real or synthetic SQL execution.
    _,calls=mock_legacy(0)
    _,args=calls[0]
    _,owner,source,key=args
    rows=[("fictional-owner","local","fictional-message",None),
          ("foreign","local","fictional-message",None),
          ("fictional-owner","other","fictional-message",None),
          ("fictional-owner","local","other-message",None),
          ("fictional-owner","local","fictional-message",12.0)]
    candidate=[row for row in rows if row[:3]==(owner,source,key) and row[3] is None]
    assert candidate==[rows[0]]

def test_fictional_sql_scope_rollback_and_repeated_noop():
    # Disposable metadata-only SQLite, no message body or actual read mark.
    _,calls=mock_legacy(0)
    legacy,args=calls[0]
    native=re.search(r'const MARK_SEEN:\s*&str\s*=\s*"([^"]*)";',SOURCE.read_text()).group(1)
    def exercise(sql):
        db=sqlite3.connect(":memory:")
        db.executescript("""CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,seen_at REAL,PRIMARY KEY(user_id,source,message_id));
            INSERT INTO messages VALUES ('fictional-owner','local','fictional-message',NULL),
            ('foreign','local','fictional-message',NULL),('fictional-owner','other','fictional-message',NULL),
            ('fictional-owner','local','other-message',NULL);""")
        try:
            db.execute("BEGIN")
            changed=db.execute(sql,args).rowcount
            repeat=db.execute(sql,args).rowcount
            rows=db.execute("SELECT user_id,source,message_id,seen_at FROM messages ORDER BY user_id,source,message_id").fetchall()
            db.rollback()
            return changed,repeat,rows,db.execute("SELECT COUNT(*) FROM messages WHERE seen_at IS NOT NULL").fetchone()[0]
        finally:
            db.close()
    expected=(1,0,[("fictional-owner","local","fictional-message",17.5),
                   ("fictional-owner","local","other-message",None),
                   ("fictional-owner","other","fictional-message",None),
                   ("foreign","local","fictional-message",None)],0)
    assert exercise(legacy)==expected
    assert exercise(native)==expected
