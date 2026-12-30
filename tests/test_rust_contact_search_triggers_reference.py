"""Fixed legacy contact trigger parity using only fictional SQLite rows."""
import ast
import re
import sqlite3
import unicodedata
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = ast.parse((ROOT / "src/universal_userio/search.py").read_text())
RUST = (ROOT / "rust/userio-read-store/src/contact_search_triggers.rs").read_text()
BASE = (ROOT / "rust/userio-read-store/src/search_document_base_schema.rs").read_text()


def fixed_triggers():
    return re.findall(r'\(\s*"([^"]+)",\s*r#"(CREATE TRIGGER.*?)"#,?\s*\)',RUST,re.S)


def normalize_sql(sql):
    return "".join(sql.split())


def legacy_triggers():
    f=next(n for n in LEGACY.body if isinstance(n,ast.FunctionDef) and n.name=="_initialize_search")
    i=next(i for i,n in enumerate(f.body) if isinstance(n,ast.Assign) and any(isinstance(t,ast.Name) and t.id=="contact_select" for t in n.targets))
    captured=[]
    exec(compile(ast.Module(body=f.body[i:i+3],type_ignores=[]),"fixed legacy trigger capture","exec"),{"db":None,"_execute_schema":lambda _,sql:captured.append(sql.strip().removesuffix(";"))})
    return captured


def fixture():
    # Only the exact existing legacy normalization function is executed.
    n=next(n for n in LEGACY.body if isinstance(n,ast.FunctionDef) and n.name=="normalize")
    scope={"unicodedata":unicodedata,"re":re}
    exec(compile(ast.Module(body=[n],type_ignores=[]),"legacy normalize","exec"),scope)
    db=sqlite3.connect(":memory:")
    db.create_function("userio_search_text",1,scope["normalize"],deterministic=True)
    db.executescript("""
      CREATE TABLE conversations(user_id TEXT NOT NULL,id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,
          identity_id TEXT,account_ref TEXT NOT NULL DEFAULT '',peer_id TEXT NOT NULL DEFAULT '',PRIMARY KEY(user_id,id));
      CREATE TABLE contact_names(user_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,name TEXT NOT NULL,PRIMARY KEY(user_id,source,sender));
      CREATE TABLE search_profiles(user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,username TEXT NOT NULL DEFAULT '',
          first_name TEXT NOT NULL DEFAULT '',last_name TEXT NOT NULL DEFAULT '',phone TEXT NOT NULL DEFAULT '',PRIMARY KEY(user_id,conversation_id));
    """)
    for _,_,sql in re.findall(r'\("([^"]+)",\s*"([^"]+)",\s*"(CREATE [^"]+)"\s*\)',BASE):
        db.execute(sql)
    return db


def test_exact_nine_fixed_triggers():
    actual=[normalize_sql(sql) for _,sql in fixed_triggers()]
    assert len(actual)==9
    assert actual==[normalize_sql(sql) for sql in legacy_triggers()]


def documents(db):
    return db.execute("SELECT user_id,text FROM search_documents ORDER BY user_id").fetchall()


def test_fictional_two_owner_derived_documents():
    db=fixture()
    for _,sql in fixed_triggers():
        db.execute(sql)
    db.executescript("""
        INSERT INTO conversations VALUES ('fictional-a','chat','max','toy sender a','','local-a','peer'),
          ('fictional-b','chat','max','toy sender b','','local-a','peer');
        INSERT INTO contact_names VALUES ('fictional-a','max','chat:local-a:peer','toy alias a');
        INSERT INTO search_profiles VALUES ('fictional-b','chat','toy profile b','','','');
    """)
    assert documents(db)==[("fictional-a","toy sender a toy alias a"),("fictional-b","toy sender b toy profile b")]
    db.executescript("""
      UPDATE search_profiles SET first_name='toy given' WHERE user_id='fictional-b';
      UPDATE conversations SET sender='toy changed a' WHERE user_id='fictional-a';
    """)
    assert documents(db)==[("fictional-a","toy changed a toy alias a"),("fictional-b","toy sender b toy profile b toy given")]
    db.executescript("""
        UPDATE contact_names SET name='toy revised a' WHERE user_id='fictional-a';
        DELETE FROM search_profiles WHERE user_id='fictional-b';
    """)
    assert documents(db)==[("fictional-a","toy changed a toy revised a"),("fictional-b","toy sender b")]
    db.execute("DELETE FROM contact_names WHERE user_id='fictional-a'")
    assert documents(db)==[("fictional-a","toy changed a"),("fictional-b","toy sender b")]
    db.execute("DELETE FROM conversations WHERE user_id='fictional-a'")
    assert documents(db)==[("fictional-b","toy sender b")]


def test_no_backfill_and_schema_rollback():
    db=fixture()
    db.execute("INSERT INTO conversations VALUES ('fictional-a','chat','local','toy existing','','','')")
    db.commit()
    db.execute("BEGIN")
    db.execute("SAVEPOINT trigger_phase")
    for name,sql in fixed_triggers():
        db.execute(sql)
        found=db.execute("SELECT sql FROM sqlite_schema WHERE name=?",(name,)).fetchone()[0]
        assert normalize_sql(found)==normalize_sql(sql)
    assert documents(db)==[]
    db.execute("ROLLBACK TO trigger_phase")
    db.execute("RELEASE trigger_phase")
    assert db.in_transaction
    assert not db.execute("SELECT 1 FROM sqlite_schema WHERE name='search_chat_insert'").fetchone()
