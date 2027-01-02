"""Exact legacy summary anchor SQL and order over fictional metadata only."""
import ast
import json
import sqlite3
from pathlib import Path
from types import SimpleNamespace

import pytest

ROOT = Path(__file__).resolve().parents[1]
LEGACY = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
FIXTURE = json.loads((ROOT / "rust/userio-read-store/tests/fixtures/summary_anchor_order.json").read_text())


def legacy_anchor():
    method=next(n for n in ast.walk(LEGACY) if isinstance(n,ast.FunctionDef) and n.name=="_message_anchor")
    scope={}
    exec(compile(ast.Module(body=[method],type_ignores=[]),"exact legacy anchor method","exec"),scope)
    return scope["_message_anchor"]


def legacy_order_query():
    method=next(n for n in ast.walk(LEGACY) if isinstance(n,ast.FunctionDef) and n.name=="conversation_summary")
    return next(n.value for n in ast.walk(method) if isinstance(n,ast.Constant) and isinstance(n.value,str) and "rowid<=?" in n.value and "received_at,rowid" in n.value)


def fixture_db():
    db=sqlite3.connect(":memory:")
    db.execute("""CREATE TABLE messages(user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
        source TEXT NOT NULL,message_id TEXT NOT NULL,received_at REAL NOT NULL,deleted_at REAL,
        PRIMARY KEY(user_id,source,message_id))""")
    db.executemany("INSERT INTO messages(rowid,user_id,conversation_id,source,message_id,received_at,deleted_at) VALUES(?,?,?,?,?,?,?)",[
        (r["rowid"],r["owner"],r["conversation_id"],r["source"],r["message_id"],r["received_at"],r["deleted_at"])
        for r in FIXTURE["rows"]
    ])
    return db


@pytest.mark.parametrize("case", FIXTURE["cases"], ids=lambda c: f'{c["message_id"]}-{c["source"]}-{c["rowid"]}-{c["frontier"]}')
def test_exact_legacy_anchor_and_frontier(case):
    db=fixture_db()
    owner="fictional-a"
    conversation="chat"
    anchor=legacy_anchor()(SimpleNamespace(_connection=db),owner,conversation,case["message_id"],case["source"],case["rowid"])
    assert anchor==case["anchor"]
    if not case["message_id"] and case["rowid"] is None:
        order="unrequested"
    elif anchor is None:
        order="unresolved"
    else:
        conflict=db.execute(legacy_order_query(),(owner,conversation,case["frontier"],owner,anchor)).fetchone()
        order="conflict" if conflict else "clear"
    assert order==case["order"]


@pytest.mark.parametrize("raw,expected",[(" +١_٠ ",10),("-9223372036854775808",-(2**63)),("9223372036854775807",2**63-1)])
def test_python_int_lexemes(raw,expected):
    assert int(raw)==expected


def test_overflow_is_not_a_valid_sqlite_rowid_binding():
    db=fixture_db()
    with pytest.raises(OverflowError):
        legacy_anchor()(SimpleNamespace(_connection=db),"fictional-a","chat","rowid:9223372036854775808")
