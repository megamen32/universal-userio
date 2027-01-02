"""Fixed legacy semantic trigger DDL over fictional metadata only."""
import ast
import re
import sqlite3
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
LEGACY = ast.parse((ROOT / "src/universal_userio/semantic_index.py").read_text())
RUST = (ROOT / "rust/userio-read-store/src/semantic_trigger_stage.rs").read_text()
BASE_FILES = [ROOT / "rust/userio-read-store/src" / f"semantic_v{version}_base_schema.rs" for version in (1,2)]


def fixed_triggers():
    return re.findall(r'\(\s*"([^"]+)",\s*r#"(CREATE TRIGGER.*?)"#,?\s*\)',RUST,re.S)


def capture_legacy():
    method=next(n for n in LEGACY.body if isinstance(n,ast.FunctionDef) and n.name=="attach_triggers")
    scope={"Any":object}
    exec(compile(ast.Module(body=[method],type_ignores=[]),"exact fixed trigger capture","exec"),scope)

    class Capture:
        def __init__(self):
            self.items=[]
        def execute(self,sql):
            if sql.strip().startswith("CREATE TRIGGER"):
                self.items.append(sql.strip())
            return self
        def fetchone(self):
            return None

    capture=Capture()
    scope["attach_triggers"](SimpleNamespace(_connection=capture))
    return capture.items


def normalized(sql):
    return "".join(sql.split())


def fixture():
    db=sqlite3.connect(":memory:")
    db.execute("""CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,
         message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,sender TEXT NOT NULL,
         body TEXT NOT NULL,received_at REAL NOT NULL,deleted_at REAL,
         PRIMARY KEY(user_id,source,message_id))""")
    for p in BASE_FILES:
        sqls=re.findall(r'const CREATE_\w+:\s*&str\s*=\s*"(CREATE [^"]+)";',p.read_text())
        for sql in sqls:
            db.execute(sql)
    return db


def hints(db):
    return db.execute("SELECT user_id,fingerprint,message_rowid,operation,revision FROM search_vector_queue_v2 ORDER BY user_id,fingerprint,message_rowid").fetchall()


def test_exact_seven_legacy_trigger_definitions():
    triggers=fixed_triggers()
    assert len(triggers)==7
    assert [normalized(sql) for _,sql in triggers]==[normalized(sql) for sql in capture_legacy()]


def test_empty_catalogue_registration_and_rollback():
    db=fixture()
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    for name,sql in fixed_triggers():
        db.execute(sql)
        found=db.execute("SELECT sql FROM sqlite_schema WHERE name=?",(name,)).fetchone()[0]
        assert normalized(found)==normalized(sql.replace("CREATE TRIGGER IF NOT EXISTS ","CREATE TRIGGER "))
    assert hints(db)==[]
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert not db.execute("SELECT 1 FROM sqlite_schema WHERE type='trigger'").fetchone()


def test_fictional_v2_owner_separation_only_known_namespaces():
    db=fixture()
    for _,sql in fixed_triggers():
        db.execute(sql)
    db.executescript("""
      INSERT INTO search_vector_namespace_v2(user_id,fingerprint,collection)
      VALUES('fixture-a','ns-a','collection-a'),('fixture-b','ns-b','collection-b'),('fixture-c','ns-c','collection-c');
      INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,received_at)
      VALUES(11,'fixture-a','toy','msg','chat','','',1);
    """)
    assert hints(db)==[("fixture-a","ns-a",11,"upsert",1)]
    db.execute("UPDATE messages SET user_id='fixture-b' WHERE rowid=11")
    assert hints(db)==[("fixture-a","ns-a",11,"delete",2),("fixture-b","ns-b",11,"upsert",1)]
    assert not any(row[0]=="fixture-c" for row in hints(db))
