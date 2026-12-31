import ast
from pathlib import Path
from typing import Any, Sequence

ROOT = Path(__file__).resolve().parents[1]
LEGACY = ROOT / "src/universal_userio/semantic_index.py"


def _legacy_status(counts, scope=(), checkpoint=81, max_rowid=300):
    node = next(n for n in ast.parse(LEGACY.read_text()).body
                if isinstance(n, ast.FunctionDef) and n.name == "_status_from_db")
    observed = []

    class Cursor:
        def __init__(self, value):
            self.value = value

        def fetchone(self):
            return (self.value,)

    class FictionalMetadata:
        def execute(self, sql, args):
            observed.append((sql, args))
            return Cursor(next(values))

    values = iter((*counts, max_rowid))
    namespace = {"Any": Any, "Sequence": Sequence,
                 "scope_checkpoint": lambda store, uid, fp: checkpoint}
    exec(compile(ast.Module(body=[node], type_ignores=[]), str(LEGACY), "exec"), namespace)
    status = namespace[node.name](None, FictionalMetadata(), "fictional-owner", "fictional-fingerprint", scope)
    assert len(observed) == 7
    assert observed[0][1] == ("fictional-owner", *scope)
    assert all(args == ("fictional-owner", "fictional-fingerprint", *scope)
               for _, args in observed[1:6])
    assert observed[6][1] == ("fictional-owner",)
    return status


def test_scope_and_global_frontier_match_legacy():
    actual = _legacy_status((3, 2, 7, 1, 0, 0), ("fictional-chat", "fictional-chat"))
    assert actual == {"checkpoint": 81, "max_rowid": 300, "live_messages": 3,
                      "indexed_messages": 2, "indexed_chunks": 7, "pending": 1,
                      "errors": 0, "partial": 0, "scope_conversations": 2,
                      "coverage_ratio": 0.6667, "complete": False}


def test_status_is_not_clamped_or_complete_when_empty_or_pending():
    for live, indexed, pending, errors, partial, expected in [
        (3, 4, 0, 0, 0, True), (3, 4, 1, 0, 0, False),
        (3, 4, 0, 1, 0, False), (3, 4, 0, 0, 1, False),
        (0, 4, 0, 0, 0, False),
    ]:
        result = _legacy_status((live, indexed, 7, pending, errors, partial), checkpoint=0)
        assert result["complete"] is expected
        assert result["coverage_ratio"] == (1.3333 if live else 0.0)
        assert result["checkpoint"] == 0


def test_python_round_four_for_ties_and_integer_extremes():
    for indexed, live, expected in [
        (1, 32, 0.0312), (3, 32, 0.0938),
        (1, 20_000, 0.0001), (3, 20_000, 0.0001),
        (2**63 - 1, 1, 9_223_372_036_854_776_000.0),
        (1, 2**63 - 1, 0.0),
    ]:
        result = _legacy_status((live, indexed, 0, 0, 0, 0))
        assert result["coverage_ratio"] == expected
