"""Exact existing last_text_bodies_for on disposable synthetic preview data."""
import ast
import json
import sqlite3
import threading
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "rust/userio-read-store/tests/fixtures/owner_list_preview.json"


def test_existing_preview_reference():
    tree = ast.parse((ROOT / "src/universal_userio/store.py").read_text())
    cls = next(node for node in tree.body if isinstance(node, ast.ClassDef)
               and node.name == "SQLiteUserIOStore")
    method = next(node for node in cls.body if isinstance(node, ast.FunctionDef)
                  and node.name == "last_text_bodies_for")
    fixture = ast.parse(
        "class Fixture:\n"
        "    def _user(self, owner):\n"
        "        assert owner == 'fixture-owner'\n"
        "        return owner\n"
    ).body[0]
    fixture.body.append(method)
    env = {}
    exec(compile(ast.fix_missing_locations(ast.Module(body=[fixture], type_ignores=[])),
                 "<existing preview store method>", "exec"), env)
    store = env["Fixture"]()
    store._lock = threading.RLock()
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    try:
        store._connection.executescript(FIXTURE.with_suffix(".sql").read_text())
        cases = json.loads(FIXTURE.read_text())
        ids = [case["id"] for case in cases
               if case["preview"].startswith("[") and case["preview"].endswith("]")]
        got = store.last_text_bodies_for(ids, user_id="fixture-owner")
        assert got == {case["id"]:case["replacement"] for case in cases
                       if case["replacement"] is not None}
        assert store.last_text_bodies_for([], user_id="fixture-owner") == {}
    finally:
        store._connection.close()


if __name__ == "__main__":
    test_existing_preview_reference()
    print("owner list preview reference PASS")
