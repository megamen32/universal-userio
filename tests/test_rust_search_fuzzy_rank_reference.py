"""Existing compiled-contract candidate score and message page ranking.

This uses the actual Python _fuzzy_score fallback (same zero/99 rejection
as the compiled core), plus exact budget/rank/page expressions extracted
from _fuzzy_message_rows. All candidate text/IDs are fictional.
"""
import ast
import inspect
import json
from pathlib import Path
from universal_userio.search import _fuzzy_message_rows, _fuzzy_score

FIXTURE = Path(__file__).resolve().parents[1] / "rust/userio-core/tests/fixtures/search_fuzzy_rank.json"


def old_expressions():
    fn = ast.parse(inspect.getsource(_fuzzy_message_rows))
    budget = next(n.value for n in ast.walk(fn) if isinstance(n, ast.Assign)
                  and any(isinstance(t, ast.Name) and t.id == "left" for t in n.targets))
    rank = next(n.args[0] for n in ast.walk(fn) if isinstance(n, ast.Call)
                and ast.unparse(n.func) == "found.append")
    page = next(n.value for n in ast.walk(fn) if isinstance(n, ast.Assign)
                and ast.unparse(n.value) == "sorted(found)[offset:offset + limit]")
    assert ast.unparse(budget) == "2000 * max(4, min(64, 2 + (offset + limit) // 50))"
    assert ast.unparse(rank) == "(score, -int(row['id']), int(row['id']))"
    return [compile(ast.Expression(x), "<old fuzzy expression>", "eval") for x in (budget, rank, page)]


def reference(case):
    budget, rank, page = old_expressions()
    offset, limit = case["offset"], case["limit"]
    left = eval(budget, {}, {"offset":offset,"limit":limit})
    initial = left
    found, ids = [], {}
    stop = "need_more"
    for batch in case["pages"]:
        if stop != "need_more":
            break
        left -= len(batch["rows"])
        for document, rowid, text in batch["rows"]:
            if rowid in case["seen"]:
                continue
            score = _fuzzy_score(case["tokens"], text, text.split())
            if score is not None:
                found.append(eval(rank, {}, {"score":score,"row":{"id":document}}))
                ids[document] = rowid
        if len(found) >= offset + limit: stop = "enough_candidates"
        elif left <= 0: stop = "budget_exhausted"
        elif batch["exhausted"]: stop = "input_exhausted"
    selected = eval(page, {}, {"found":found,"offset":offset,"limit":limit})
    return {"initial_budget":initial,"remaining":left,"stop":stop,
            "rows":[[doc,ids[doc],score,1.0/(1.0+score)] for score,_,doc in selected]}


def cases():
    return json.loads(FIXTURE.read_text())


def test_native_fuzzy_score_and_order_reference():
    for case in cases():
        assert reference(case) == case["expected"], case["name"]


if __name__ == "__main__":
    print(json.dumps([{**case,"expected":reference(case)} for case in cases()],indent=2))
