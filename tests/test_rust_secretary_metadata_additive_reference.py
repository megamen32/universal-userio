"""Exact legacy secretary additive DDL, isolated metadata only."""
import ast
import re
import sqlite3
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
LEGACY = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
RUST = (ROOT / "rust/userio-read-store/src/secretary_metadata_additive.rs").read_text()

PRE_RETRY = """CREATE TABLE conversation_secretary_jobs (
 user_id TEXT NOT NULL,job_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
 event_seq INTEGER NOT NULL,triage_request_id TEXT NOT NULL,actor TEXT NOT NULL,
 status TEXT NOT NULL,worker_id TEXT,session_id TEXT,session_url TEXT,
 result_text TEXT,last_error TEXT,created_at REAL NOT NULL,updated_at REAL NOT NULL,
 PRIMARY KEY(user_id,job_id),UNIQUE(user_id,conversation_id,event_seq)
)"""


def fixed_sql():
    return [(name,sql.replace("main.","")) for name,sql in re.findall(
        r'\(\s*"([^"]+)",\s*"(ALTER TABLE[^"]+)",?\s*\)',RUST)]


def test_exact_four_legacy_definitions_in_order():
    f=next(n for n in ast.walk(LEGACY) if isinstance(n,ast.FunctionDef) and n.name=="_data_schema")
    loop=next(n for n in ast.walk(f) if isinstance(n,ast.For) and isinstance(n.iter,ast.Tuple)
        and len(n.iter.elts)==4 and isinstance(n.iter.elts[0],ast.Constant)
        and n.iter.elts[0].value=="source TEXT NOT NULL DEFAULT ''")
    definitions=ast.literal_eval(loop.iter)
    assert fixed_sql()==[(definition.split()[0],f"ALTER TABLE conversation_secretary_jobs ADD COLUMN {definition}") for definition in definitions]


@pytest.mark.parametrize("already",range(4))
def test_exact_legacy_partial_metadata_and_rollback(already):
    db=sqlite3.connect(":memory:")
    db.execute(PRE_RETRY)
    for _,sql in fixed_sql()[:already]:
        db.execute(sql)
    before=db.execute("PRAGMA table_xinfo(conversation_secretary_jobs)").fetchall()
    v=db.execute("PRAGMA schema_version").fetchone()[0]
    db.execute("BEGIN")
    db.execute("SAVEPOINT phase")
    for _,sql in fixed_sql()[already:]:
        db.execute(sql)
    fields=db.execute("PRAGMA table_xinfo(conversation_secretary_jobs)").fetchall()
    assert [r[1:] for r in fields[-4:]]==[
        (name,"TEXT",1,"''",0,0) for name,_ in fixed_sql()
    ]
    db.execute("ROLLBACK TO phase")
    db.execute("RELEASE phase")
    assert db.in_transaction
    assert db.execute("PRAGMA table_xinfo(conversation_secretary_jobs)").fetchall()==before
    assert db.execute("PRAGMA schema_version").fetchone()[0]==v
