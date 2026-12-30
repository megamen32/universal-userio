import ast
import json
import types
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]

# Run the actual legacy method with an in-memory synthetic source, without
# importing the recorder, worker, remote transport or any provider.
legacy_path = ROOT / "src/universal_userio/telemost/meetings.py"
tree = ast.parse(legacy_path.read_text())
meetings_class = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "Meetings")
method = next(node for node in meetings_class.body if isinstance(node, ast.FunctionDef) and node.name == "list")
def unexpected_native(*args, **kwargs):
    raise AssertionError("explicit legacy rollback must not call the native evaluator")


# The legacy reference deliberately selects the existing explicit rollback;
# the separate runtime fixture exercises the selected-native branch.
scope = {"json": json, "configured_read_evaluator": lambda: None,
         "evaluate_result": unexpected_native}
exec(compile(ast.Module(body=[method], type_ignores=[]), str(legacy_path), "exec"), scope)
legacy_list = scope["list"]


class FakePath:
    def __init__(self, record):
        self.record = record

    def read_text(self):
        return json.dumps(self.record)


class FakeRoot:
    def __init__(self, rows, available=True):
        self.rows = rows
        self.available = available

    def exists(self):
        return self.available

    def glob(self, pattern):
        assert pattern == "*/meeting.json"
        return iter(FakePath(record) for record in self.rows)


def legacy(records, available=True):
    return legacy_list(types.SimpleNamespace(root=FakeRoot(records, available)), "fixture-owner")


def row(id, time, status="pending"):
    return {"id": id, "started_at": time, "status": status, "owner": "fixture-owner"}


class TelemostMetadataReference(unittest.TestCase):
    def test_existing_list_stable_ties(self):
        records = [row("first", 2), row("old", 1), row("tie", 2.0)]
        self.assertEqual(legacy(records), [records[0], records[2], records[1]])

    def test_existing_list_sorts_then_bounds_50(self):
        records = [row(str(i), i) for i in range(61)]
        result = legacy(records)
        self.assertEqual(len(result), 50)
        self.assertEqual(result[0]["id"], "60")
        self.assertEqual(result[-1]["id"], "11")

    def test_existing_list_empty(self):
        self.assertEqual(legacy([]), [])
        self.assertEqual(legacy([row("unavailable", 1)], available=False), [])

    def test_native_candidate_present(self):
        rust = ROOT / "rust/userio-core/src"
        self.assertTrue((rust / "telemost_metadata_projection.rs").is_file())
        self.assertTrue((rust / "telemost_metadata_adapter.rs").is_file())


if __name__ == "__main__":
    unittest.main()
