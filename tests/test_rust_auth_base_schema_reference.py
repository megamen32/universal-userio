from pathlib import Path
import ast
import re
import sqlite3

ROOT=Path(__file__).resolve().parents[1]
MODULE=ROOT/"rust/userio-read-store/src/auth_base_schema.rs"
STORE=ROOT/"src/universal_userio/store.py"


def legacy_base_ddls():
    tree=ast.parse(STORE.read_text())
    fn=next(x for x in ast.walk(tree) if isinstance(x,ast.FunctionDef) and x.name=="_auth_schema")
    script=next(x.value for x in ast.walk(fn) if isinstance(x,ast.Constant)
                and isinstance(x.value,str) and "CREATE TABLE IF NOT EXISTS users" in x.value)
    result=[]
    stmt=""
    for ch in script:
        stmt+=ch
        if ch==";" and sqlite3.complete_statement(stmt):
            result.append(stmt.strip())
            stmt=""
    return result


def native_base_ddls():
    return re.findall(r'r#"(CREATE (?:UNIQUE )?(?:TABLE|INDEX) IF NOT EXISTS main\..*?;)"#',
                      MODULE.read_text(),re.S)


def test_native_exact_fixed_legacy_base_definitions_and_order():
    assert [s.replace("main.","",1) for s in native_base_ddls()]==legacy_base_ddls()
    assert len(native_base_ddls())==16
    source=MODULE.read_text()
    assert not re.search(r"\b(?:INSERT INTO|UPDATE\s|DELETE FROM|REPLACE INTO|ALTER TABLE)\b",source)


def snapshot(db):
    return db.execute("SELECT name,type,tbl_name,sql FROM sqlite_schema ORDER BY rowid").fetchall()


def test_exact_auth_base_empty_schema_metadata_and_rollback_only_fixture():
    with sqlite3.connect(":memory:") as native,sqlite3.connect(":memory:") as legacy:
        native.execute("BEGIN")
        for ddl in native_base_ddls():
            native.execute(ddl)
        first=snapshot(native)
        for ddl in native_base_ddls():
            native.execute(ddl)
        for ddl in legacy_base_ddls():
            legacy.execute(ddl)
        assert snapshot(native)==first==snapshot(legacy)
        assert not any(row[0]=="api_tokens_task_mandate_idx" for row in first)
        native.rollback()
        assert snapshot(native)==[]



def test_known_preadditive_shapes_unchanged_and_no_post_base_index():
    with sqlite3.connect(":memory:") as db:
        db.execute("""CREATE TABLE users (
           id TEXT PRIMARY KEY,username TEXT UNIQUE NOT NULL COLLATE NOCASE,
           password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
           role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL)""")
        db.execute("""CREATE TABLE api_tokens (
           id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
           created_at REAL NOT NULL,revoked_at REAL)""")
        before=snapshot(db)
        db.execute("BEGIN")
        for ddl in native_base_ddls():
            db.execute(ddl)
        assert all(row in snapshot(db) for row in before)
        assert not any(row[0]=="api_tokens_task_mandate_idx" for row in snapshot(db))
        assert not any(row[1]=="trigger" for row in snapshot(db))
        db.rollback()
        assert snapshot(db)==before
