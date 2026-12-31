"""Compare selected fictional config values and isolated SQLite memory policy.

No actual environment values, path, database file or writer is accessed.
"""
import ast
import json
import sqlite3
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/writer_connection_policy.json"
SOURCE = ROOT / "src/universal_userio/store.py"
NAMES = ("SQLITE_BUSY_TIMEOUT_MS", "SQLITE_WAL_AUTOCHECKPOINT_PAGES", "SQLITE_JOURNAL_SIZE_LIMIT_BYTES")


def legacy_selector(values):
    tree = ast.parse(SOURCE.read_text())
    statements = [n for n in tree.body if
                  isinstance(n, ast.FunctionDef) and n.name == "_sqlite_env_int" or
                  isinstance(n, ast.Assign) and len(n.targets) == 1 and
                  isinstance(n.targets[0], ast.Name) and n.targets[0].id in NAMES]
    env = {"USERIO_" + k: v for k, v in zip(NAMES, values) if v is not None}
    namespace = {"os": SimpleNamespace(environ=env)}
    exec(compile(ast.Module(body=statements, type_ignores=[]), "<legacy>", "exec"), namespace)
    return [namespace[n] for n in NAMES]


def reference():
    inputs = [
        [None, None, None],
        ["12345", "1100", "3000000"],
        ["0", "-1", "1"],
        ["9999999999999999999999", "100001", "4294967297"],
        [" +1_234 ", "١٢٣٤", " ６７１０８８６４ "],
        ["", "2__4", "2.5"],
        ["1_", "_42", "0x100000"],
        ["-9999999999999999999", "9", "1048576"],
        ["1000", "100", "4294967296"],
    ]
    return [{"input": values, "expected": legacy_selector(values)} for values in inputs]


def test_fictional_config_reference():
    assert reference() == json.loads(FIXTURE.read_text())


def test_legacy_constructor_memory_pragma_results():
    tree = ast.parse(SOURCE.read_text())
    clazz = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "SQLiteUserIOStore")
    init = next(n for n in clazz.body if isinstance(n, ast.FunctionDef) and n.name == "__init__")
    with_block = next(n for n in init.body if isinstance(n, ast.With))
    statements = with_block.body[:5]
    assert all(isinstance(n, ast.Expr) and isinstance(n.value, ast.Call) for n in statements)
    values = legacy_selector(["12345", "1100", "3000000"])
    db = sqlite3.connect(":memory:")
    try:
        exec(compile(ast.Module(body=statements, type_ignores=[]), "<legacy>", "exec"),
             {**dict(zip(NAMES, values)), "self": SimpleNamespace(_connection=db)})
        assert db.execute("PRAGMA busy_timeout").fetchone() == (12345,)
        assert db.execute("PRAGMA journal_mode").fetchone() == ("memory",)
        assert db.execute("PRAGMA synchronous").fetchone() == (1,)
        assert db.execute("PRAGMA wal_autocheckpoint").fetchone() == (1100,)
        assert db.execute("PRAGMA journal_size_limit").fetchone() == (3000000,)
        assert db.execute("SELECT count(*)=1 AND sum(name='main' AND file='')=1 FROM pragma_database_list").fetchone() == (1,)
    finally:
        db.close()
