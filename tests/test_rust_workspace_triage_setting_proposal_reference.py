"""Fixed triage settings mutation contract against actual legacy methods; toy DB only."""
import ast
import sqlite3
from pathlib import Path
from contextlib import nullcontext
from types import SimpleNamespace
import pytest

ROOT = Path(__file__).resolve().parents[1]
SQL = ROOT / "rust/userio-read-store/src/workspace_triage_setting_proposal.sql"

def fixture():
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    db.executescript("""CREATE TABLE workspace_triage_settings(
      user_id TEXT PRIMARY KEY, enabled INTEGER NOT NULL DEFAULT 1,
      threshold REAL NOT NULL DEFAULT 0.75, min_confidence REAL NOT NULL DEFAULT 0.65,
      revision INTEGER NOT NULL DEFAULT 1, updated_at REAL NOT NULL);
      INSERT INTO workspace_triage_settings VALUES ('a',0,0.2,0.9,7,11.25),('b',1,1.0,0.0,99,88.5);""")
    return db

def legacy(db):
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    names = {"workspace_triage_settings", "set_workspace_triage_settings"}
    functions = [n for n in ast.walk(tree) if isinstance(n, ast.FunctionDef) and n.name in names]
    ns = {"time": SimpleNamespace(time=lambda: 123.5)}
    exec(compile(ast.Module(body=functions, type_ignores=[]), "<actual legacy>", "exec"), ns)
    class Store:
        _connection = db
        _lock = nullcontext()
        def _user(self, owner):
            return owner
        workspace_triage_settings = ns["workspace_triage_settings"]
        set_workspace_triage_settings = ns["set_workspace_triage_settings"]
    return Store()

def test_fixed_statement_matches_legacy_and_conflict_revision_rollback():
    expected, actual = fixture(), fixture()
    store = legacy(expected)
    # The source constant must preserve actual INSERT/update and revision semantics.
    sql = SQL.read_text()
    for owner, patch, params in [
        ("new", {"threshold": 0.5}, (1, 0.5, 0.65, 2)),
        ("a", {"enabled": True}, (1, 0.2, 0.9, 8)),
        ("a", {"enabled": True}, (1, 0.2, 0.9, 9)),
        ("a", {"min_confidence": 0.0}, (1, 0.2, 0.0, 10)),
    ]:
        legacy_result = store.set_workspace_triage_settings(user_id=owner, **patch)
        actual.execute(sql, (owner, *params, 123.5))
        assert legacy(actual).workspace_triage_settings(user_id=owner) == legacy_result
        assert legacy(actual).workspace_triage_settings(user_id="b")["revision"] == 99
    actual.rollback()
    assert legacy(actual).workspace_triage_settings(user_id="a")["revision"] == 7
    assert legacy(actual).workspace_triage_settings(user_id="new")["revision"] == 1

def test_actual_legacy_refusals_do_not_change_rows():
    db = fixture()
    store = legacy(db)
    for patch, error in [
        ({}, "at least one"),
        ({"enabled": 1}, "enabled must be a boolean"),
        ({"threshold": True}, "threshold must be between 0 and 1"),
        ({"threshold": float("inf")}, "threshold must be between 0 and 1"),
        ({"min_confidence": -0.1}, "min_confidence must be between 0 and 1"),
    ]:
        with pytest.raises(ValueError, match=error):
            store.set_workspace_triage_settings(user_id="a", **patch)
    assert store.workspace_triage_settings(user_id="a")["revision"] == 7
