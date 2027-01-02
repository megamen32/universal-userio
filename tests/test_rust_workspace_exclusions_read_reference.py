"""Actual legacy exclusion query compared with the fixed native SQL."""
import ast
import sqlite3
import threading
from pathlib import Path

ROOT=Path(__file__).resolve().parents[1]
RUST=ROOT/"rust/userio-read-store"
SQL=RUST/"src/workspace_exclusions_read.sql"

def fixture():
    db=sqlite3.connect(":memory:")
    db.row_factory=sqlite3.Row
    db.executescript((RUST/"tests/fixtures/workspace_exclusions_read.sql").read_text())
    return db

def legacy(db,user):
    tree=ast.parse((ROOT/"src/universal_userio/store.py").read_text())
    cls=next(x for x in tree.body if isinstance(x,ast.ClassDef) and x.name=="SQLiteUserIOStore")
    fn=next(x for x in cls.body if isinstance(x,ast.FunctionDef) and x.name=="workspace_exclusions")
    ns={}
    exec(compile(ast.Module(body=[fn],type_ignores=[]),"<legacy exclusion list>","exec"),ns)
    class Toy:
        _connection=db
        _lock=threading.RLock()
        def _user(self,uid): return uid
    return ns["workspace_exclusions"](Toy(),user_id=user)

def test_legacy_orphan_null_owner_and_stable_order():
    rows=legacy(fixture(),"fixture-owner")
    assert [r["conversation_id"] for r in rows]==["orphan","c1","c2"]
    assert rows[0]["chat_name"] is None
    assert rows[1]["chat_name"]=="Toy chat one" and rows[1]["reason"]==""
    assert all(r["reason"]!="foreign rule" for r in rows)

def test_native_exact_same_owner_sql_and_empty():
    db=fixture()
    for owner in ("fixture-owner","foreign-owner","absent"):
        assert [dict(r) for r in db.execute(SQL.read_text(),(owner,))]==legacy(db,owner)

def test_existing_read_gate_and_no_mutation():
    source=(RUST/"src/workspace_exclusions_read.rs").read_text()
    assert "require_verified_read(read)?" in source and "unchecked_transaction()" in source
    assert "Option<String>" in source and "owner.user_id()" in source
    assert all(x not in source for x in ("execute(", "execute_batch(", "from_admission(", "OpenFlags::"))

def test_native_primary_transport_dispatches_exact_existing_exclusion_read():
    surface=(ROOT/"src/universal_userio/mcp_surface.py").read_text()
    assert '"userio.workspace.exclusions.list": "read"' in surface
    assert '"exclusions": self._store.workspace_exclusions(user_id=user_id)' in surface
    source=(RUST/"src/primary_mcp_admission.rs").read_text()
    assert 'Some("userio.workspace.exclusions.list")' in source
    assert "workspace_exclusions_list_in_snapshot(" in (RUST/"src/primary_mcp_read_body.rs").read_text()
