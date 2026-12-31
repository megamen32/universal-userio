"""Exact legacy additive receipt DDL, isolated fictional in-memory schema."""
import ast
import re
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LEGACY = (ROOT / "src/universal_userio/store.py").read_text()
RUST = (ROOT / "rust/userio-read-store/src/message_outbox_receipt_schema.rs").read_text()
NATIVE_TEST = (ROOT / "rust/userio-read-store/src/message_outbox_receipt_schema_tests.rs").read_text()


def fixed_sql(source, name):
    return re.search(rf'const {name}: &str =\s*"([^"]+)";', source).group(1)


def legacy_ddl():
    tree = ast.parse(LEGACY)
    tuples = [n for n in ast.walk(tree) if isinstance(n, ast.Tuple)
              and len(n.elts) == 2 and isinstance(n.elts[0], ast.Constant)
              and n.elts[0].value == "outbox_receipt"]
    assert len(tuples) == 1
    name, shape = ast.literal_eval(tuples[0])
    return f"ALTER TABLE messages ADD COLUMN {name} {shape}"


def test_exact_legacy_receipt_addition():
    assert fixed_sql(RUST, "ADD_RECEIPT").replace("main.", "") == legacy_ddl()


def test_fictional_default_existing_raw_value_and_rollback():
    db = sqlite3.connect(":memory:")
    db.execute(fixed_sql(NATIVE_TEST, "PRE_RECEIPT"))
    db.execute(fixed_sql(NATIVE_TEST, "FICTIONAL_ROWS"))
    db.commit()
    schema_before = db.execute("PRAGMA schema_version").fetchone()
    db.execute("BEGIN")
    db.execute("CREATE TABLE preceding_fixture(name TEXT)")
    db.execute(legacy_ddl())
    assert db.execute("SELECT user_id,outbox_receipt FROM messages ORDER BY user_id").fetchall() == [
        ("fixture-a", ""), ("fixture-b", "")
    ]
    assert db.execute("SELECT type,\"notnull\",dflt_value,pk,hidden FROM pragma_table_xinfo('messages') WHERE name='outbox_receipt'").fetchone() == ("TEXT", 1, "''", 0, 0)
    db.rollback()
    assert db.execute("PRAGMA schema_version").fetchone() == schema_before
    assert not db.execute("SELECT name FROM pragma_table_xinfo('messages') WHERE name='outbox_receipt'").fetchall()
    db.execute(legacy_ddl())
    db.execute("UPDATE messages SET outbox_receipt='fixture raw' WHERE user_id='fixture-a'")
    assert db.execute("SELECT user_id,outbox_receipt FROM messages ORDER BY user_id").fetchall() == [
        ("fixture-a", "fixture raw"), ("fixture-b", "")
    ]
    db.close()
