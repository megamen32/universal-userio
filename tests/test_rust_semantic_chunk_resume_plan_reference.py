import ast
from pathlib import Path

LEGACY = Path(__file__).resolve().parents[1] / "src/universal_userio/semantic_index.py"


def resume_metadata(facts):
    fn = next(node for node in ast.parse(LEGACY.read_text()).body
              if isinstance(node, ast.FunctionDef) and node.name == "index_rows")
    loop = next(node for node in fn.body if isinstance(node, ast.For)
                and any(isinstance(n, ast.Call) and isinstance(n.func, ast.Name)
                        and n.func.id == "chunk_text" for n in ast.walk(node)))
    lookups = []
    by_id = {rowid: (state, matches, count) for rowid, total, state, matches, count in facts}

    def read(_store, sql, args):
        assert args[:2] == ("fictional-owner", "fictional-fingerprint")
        rowid = args[2]
        lookups.append(rowid)
        if "revision" in sql:
            return None
        state, matches, count = by_id[rowid]
        if state is None:
            return None
        return {"state": state, "body_sha256": "same-marker" if matches else "different-marker",
                "chunks": count}

    # All inputs are fictional count markers, not bodies; callbacks do not
    # hash data or create actual vector chunks.
    ns = {"rows": [{"rowid": rowid, "body": total}
                   for rowid, total, *_ in facts],
          "chunk_text": lambda total, **_: range(total),
          "evaluator": None, "body_hash": lambda _: "same-marker",
          "store": None, "uid": "fictional-owner", "fingerprint": "fictional-fingerprint",
          "read_one": read, "hints": {}, "already_written": {}, "plan": []}
    exec(compile(ast.Module(body=[loop], type_ignores=[]), str(LEGACY), "exec"), ns)
    return ns["already_written"], [(row["rowid"], index) for row, index, *_ in ns["plan"]], lookups


def test_ordered_partial_resume_clamp_and_source_mismatch():
    already, plan, lookups = resume_metadata([
        (18, 5, "partial", True, 2), (4, 3, "partial", True, 9), (11, 5, "partial", False, 3)])
    assert already == {18: 2, 4: 3, 11: 0}
    assert plan == [(18, i) for i in range(2, 5)] + [(11, i) for i in range(5)]
    assert lookups == [18, 18, 4, 4, 11, 11]


def test_zero_total_no_lookup_and_other_prior_forms_restart():
    already, plan, lookups = resume_metadata([
        (7, 0, "partial", True, 2), (6, 2, None, False, None),
        (5, 2, "indexed", True, 2), (4, 2, "partial", True, None),
        (3, 2, "partial", True, -5)])
    assert already == {6: 0, 5: 0, 4: 0, 3: 0}
    assert plan == [(rowid, i) for rowid in (6, 5, 4, 3) for i in range(2)]
    assert 7 not in lookups


def test_fully_resumed_row_has_no_new_chunk_plan_not_a_receipt():
    already, plan, _ = resume_metadata([(3, 2, "partial", True, 2)])
    assert already == {3: 2}
    assert plan == []
