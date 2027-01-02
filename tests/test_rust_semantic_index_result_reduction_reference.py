import ast
from pathlib import Path

LEGACY = Path(__file__).resolve().parents[1] / "src/universal_userio/semantic_index.py"


def observed_result(facts, stopped):
    fn = next(node for node in ast.parse(LEGACY.read_text()).body
              if isinstance(node, ast.FunctionDef) and node.name == "index_rows")
    # Execute only historical final row classification and returned counters,
    # after supplying explicit confirmed-chunk metadata. No provider or DB.
    loop = next(node for node in fn.body if isinstance(node, ast.For)
                and any(isinstance(n, ast.Call) and isinstance(n.func, ast.Name)
                        and n.func.id == "_write_state" for n in ast.walk(node)))
    returned = fn.body[-1]
    assert isinstance(returned, ast.Return)
    states = []
    ns = {"rows": [{"rowid": rowid, "body": "unused-fictional-marker"}
                   for rowid, *_ in facts],
          "written": {rowid: prior + ack for rowid, total, prior, ack, failed in facts},
          "totals": {rowid: total for rowid, total, prior, ack, failed in facts if ack},
          "failing": {rowid: "fictional failure" for rowid, total, prior, ack, failed in facts if failed},
          "indexed": 0, "partial": 0, "highest_complete": 0,
          "chunk_count": sum(ack for _, _, _, ack, _ in facts),
          "stopped": stopped, "store": None, "uid": "fictional-owner",
          "fingerprint": "fictional-fingerprint", "body_hash": lambda _: "unused-marker",
          "_write_state": lambda store, uid, fp, row, count, digest, state, *error:
              states.append((row["rowid"], count, state))}
    exec(compile(ast.Module(body=[loop], type_ignores=[]), str(LEGACY), "exec"), ns)
    result = eval(compile(ast.Expression(returned.value), str(LEGACY), "eval"), ns)
    return states, result


def test_failed_batch_precedence_and_row_counts():
    states, result = observed_result([(12, 4, 0, 4, 0), (7, 9, 0, 4, 5), (15, 5, 0, 0, 3)], True)
    assert states == [(12, 4, "indexed"), (7, 4, "error"), (15, 0, "error")]
    assert result == {"indexed": 1, "chunks": 8, "failed": 2, "partial": 0,
                      "complete_through": 12, "stopped": 1}


def test_deadline_partial_and_prior_only_historical_classification():
    states, result = observed_result([(9, 10, 0, 8, 0), (15, 6, 2, 0, 0), (6, 1, 0, 0, 0)], True)
    assert states == [(9, 8, "partial"), (15, 2, "indexed")]
    assert result == {"indexed": 1, "chunks": 8, "failed": 0, "partial": 1,
                      "complete_through": 15, "stopped": 1}


def test_exhausted_and_empty():
    states, result = observed_result([(12, 5, 2, 3, 0), (7, 4, 4, 0, 0), (20, 0, 0, 0, 0)], False)
    assert states == [(12, 5, "indexed"), (7, 4, "indexed")]
    assert result == {"indexed": 2, "chunks": 3, "failed": 0, "partial": 0,
                      "complete_through": 12, "stopped": 0}
    assert observed_result([], False) == ([], {key: 0 for key in result})
