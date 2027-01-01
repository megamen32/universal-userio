from pathlib import Path
import ast
import re
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
MODULE=ROOT/"rust/userio-read-store/src/auth_additive_schema_migration.rs"
BASE=ROOT/"rust/userio-read-store/src/auth_base_schema.rs"
STORE=ROOT/"src/universal_userio/store.py"


def legacy_additions():
    tree=ast.parse(STORE.read_text())
    fn=next(x for x in ast.walk(tree) if isinstance(x,ast.FunctionDef) and x.name=="_auth_schema")
    strings=[x.value for x in ast.walk(fn) if isinstance(x,ast.Constant) and isinstance(x.value,str)]
    user=next(s for s in strings if s.startswith("ALTER TABLE users ADD COLUMN"))
    index=next(s for s in strings if s.startswith("CREATE UNIQUE INDEX IF NOT EXISTS api_tokens_task_mandate_idx"))
    loop=next(x for x in ast.walk(fn) if isinstance(x,ast.For) and isinstance(x.iter,ast.Tuple)
              and "account_refs" in ast.unparse(x.iter))
    tokens=["ALTER TABLE api_tokens ADD COLUMN "+name+" "+definition
            for name,definition in ast.literal_eval(loop.iter)]
    return [user,*tokens,index]


def native_additions():
    return [s.replace("main.","",1) for s in re.findall(
        r'"((?:ALTER TABLE|CREATE UNIQUE INDEX IF NOT EXISTS) main\.[^"]+)"',MODULE.read_text())]


def test_exact_fixed_legacy_additive_schema_order():
    assert native_additions()==legacy_additions()
    source=MODULE.read_text()
    assert not re.search(r"\b(?:INSERT INTO|UPDATE\s|DELETE FROM|REPLACE INTO)\b",source)


def snapshot(db):
    return db.execute("SELECT name,type,tbl_name,sql FROM sqlite_schema ORDER BY rowid").fetchall()


def test_old_empty_metadata_matches_legacy_additions_and_rolls_back():
    old="""CREATE TABLE users (
       id TEXT PRIMARY KEY,username TEXT UNIQUE NOT NULL COLLATE NOCASE,
       password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
       role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL);
       CREATE TABLE api_tokens (
       id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
       created_at REAL NOT NULL,revoked_at REAL);"""
    with sqlite3.connect(":memory:") as native,sqlite3.connect(":memory:") as legacy:
        native.executescript(old)
        legacy.executescript(old)
        before=snapshot(native)
        native.execute("BEGIN")
        for ddl in native_additions():
            native.execute(ddl)
        for ddl in legacy_additions():
            legacy.execute(ddl)
        assert snapshot(native)==snapshot(legacy)
        assert native.execute("PRAGMA table_xinfo(users)").fetchall()[-1][1:6]==(
            "auth_kind","TEXT",1,"'password'",0)
        metadata=native.execute("PRAGMA table_xinfo(api_tokens)").fetchall()
        assert [row[1] for row in metadata][-8:]==[
            "kind","token_type","expires_at","oauth_client_id","scope","account_refs","mandate_id","hidden_chats"]
        assert metadata[-1][1:6]==("hidden_chats","TEXT",0,None,0)
        native.rollback()
        assert snapshot(native)==before



def test_additive_schema_leaves_table_rootpages_and_existing_columns_in_place():
    with sqlite3.connect(":memory:") as db:
        base=re.findall(r'r#"(CREATE (?:UNIQUE )?(?:TABLE|INDEX) IF NOT EXISTS main\..*?;)"#',
                        BASE.read_text(),re.S)
        for ddl in base:
            db.execute(ddl)
        roots=db.execute("SELECT name,rootpage FROM sqlite_schema WHERE name IN ('users','api_tokens') ORDER BY name").fetchall()
        before={table:db.execute("PRAGMA table_xinfo("+table+")").fetchall()
                for table in ("users","api_tokens")}
        db.execute("BEGIN")
        for ddl in native_additions():
            match=re.match(r"ALTER TABLE (\w+) ADD COLUMN (\w+)",ddl)
            if match and any(r[1]==match[2] for r in db.execute("PRAGMA table_xinfo("+match[1]+")")):
                continue
            db.execute(ddl)
        assert db.execute("SELECT name,rootpage FROM sqlite_schema WHERE name IN ('users','api_tokens') ORDER BY name").fetchall()==roots
        for table,metadata in before.items():
            assert db.execute("PRAGMA table_xinfo("+table+")").fetchall()[:len(metadata)]==metadata
        db.rollback()
