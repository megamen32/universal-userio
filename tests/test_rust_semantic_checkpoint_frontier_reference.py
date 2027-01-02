import ast
from pathlib import Path

LEGACY = Path(__file__).resolve().parents[1] / "src/universal_userio/semantic_index.py"


def frontier(advance, checkpoint, rowids, observed):
    index = next(node for node in ast.parse(LEGACY.read_text()).body
                 if isinstance(node, ast.FunctionDef) and node.name == "index_rows")
    branch = next(node for node in index.body
                  if isinstance(node, ast.If) and isinstance(node.test, ast.Name)
                  and node.test.id == "advance")
    reads, writes = [], []
    states = iter(observed)

    def read(_store, sql, args):
        assert "user_id=? AND fingerprint=? AND message_rowid=?" in sql
        assert args[:2] == ("fictional-owner", "fictional-fingerprint")
        reads.append(args[2])
        result = next(states)
        if result is None:
            return None
        state, matches = result
        return {"state": state, "body_sha256": "equal-marker" if matches else "different-marker"}

    def write(_store, sql, args):
        assert "SET checkpoint=max(checkpoint,?)" in sql
        assert args[1:] == ("fictional-owner", "fictional-fingerprint")
        writes.append(args[0])

    # The body_hash callback only compares fixed fictional metadata markers;
    # neither message contents nor hashing nor a real DB is involved.
    ns = {"advance": advance, "scope_checkpoint": lambda *_: checkpoint or 0,
          "store": None, "uid": "fictional-owner", "fingerprint": "fictional-fingerprint",
          "rows": [{"rowid": n, "body": "unused-fictional-marker"} for n in rowids],
          "read_one": read, "write": write, "body_hash": lambda _: "equal-marker"}
    exec(compile(ast.Module(body=[branch], type_ignores=[]), str(LEGACY), "exec"), ns)
    return reads, writes


def test_first_miss_stops_even_when_tail_would_be_larger():
    assert frontier(True, 10, [13, 11, 99], [("indexed", True), None]) == ([13, 11], [13])
    for mismatch in [("partial", True), ("indexed", False), ("INDEXED", True)]:
        assert frontier(True, 2, [7, 9], [mismatch]) == ([7], [2])


def test_keeps_source_order_and_max_and_absent_namespace_defaults_zero():
    assert frontier(True, 10, [7, 12, 8], [("indexed", True)] * 3) == ([7, 12, 8], [12])
    assert frontier(True, 50, [7], [("indexed", True)]) == ([7], [50])
    assert frontier(True, None, [], []) == ([], [0])


def test_disabled_advance_neither_reads_nor_proposes():
    assert frontier(False, None, [7], []) == ([], [])
