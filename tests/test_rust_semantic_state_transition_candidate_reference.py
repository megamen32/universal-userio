import ast
from pathlib import Path
from typing import Any
from types import SimpleNamespace

LEGACY = Path(__file__).resolve().parents[1] / "src/universal_userio/semantic_index.py"


def state_write_proposal(current, target_state="indexed", count=2, error=""):
    fn = next(node for node in ast.parse(LEGACY.read_text()).body
              if isinstance(node, ast.FunctionDef) and node.name == "_write_state")
    fn.body = [node for node in fn.body if not isinstance(node, ast.ImportFrom)]
    calls = []

    def read(_store, sql, args):
        assert "WHERE user_id=? AND fingerprint=? AND message_rowid=?" in sql
        assert args == ("fictional-owner", "fictional-fingerprint", 7)
        return current

    def write(_store, sql, args):
        assert "ON CONFLICT(user_id,fingerprint,message_rowid)" in sql
        calls.append(args)

    ns = {"Any": Any, "read_one": read, "write": write,
          "time": SimpleNamespace(time=lambda: 1)}
    exec(compile(ast.Module(body=[fn], type_ignores=[]), str(LEGACY), "exec"), ns)
    ns[fn.name](None, "fictional-owner", "fictional-fingerprint",
                {"rowid": 7, "conversation_id": "fictional-chat", "message_id": "fictional-message"},
                count, "fictional-comparison-marker", target_state, error)
    return calls


def exact(state="indexed", chunks=2, error=""):
    return {"user_id": "fictional-owner", "conversation_id": "fictional-chat",
            "message_id": "fictional-message", "body_sha256": "fictional-comparison-marker",
            "chunks": chunks, "state": state, "error": error}


def test_exact_equal_state_is_noop():
    assert state_write_proposal(exact()) == []
    assert state_write_proposal(exact("partial", 8, "fictional-partial"), "partial", 8, "fictional-partial") == []
    assert state_write_proposal(exact("error", 0, "fictional-error"), "error", 0, "fictional-error") == []


def test_each_exact_comparison_mismatch_requests_change():
    for key, changed in [("conversation_id", "other-fictional-chat"), ("message_id", "other-fictional-message"),
                         ("body_sha256", "different-marker"), ("chunks", 1), ("state", "partial"),
                         ("error", "fictional-old-error")]:
        current = exact()
        current[key] = changed
        assert len(state_write_proposal(current)) == 1
    assert len(state_write_proposal(None)) == 1


def test_diagnostic_proposal_shape_is_not_execution():
    assert state_write_proposal(None, "error", 8, "fictional-failure") == [
        (7, "fictional-owner", "fictional-fingerprint", "fictional-chat", "fictional-message",
         "fictional-comparison-marker", 8, "error", "fictional-failure", 1)]
