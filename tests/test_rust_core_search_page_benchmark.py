"""Conversation-style fuzzy page diagnostic, not a selected production batch route.

The production SQL candidate selection, attachments, deadline and auth stay out
of this source-only workload. The existing row scorer is exercised with a
query-local Python distance cache; the prospective page-batch diagnostic uses
the same prepared native payload and score checks but is not wired to search.
"""
from functools import lru_cache
import json
import os
from statistics import median
from time import perf_counter

import pytest

from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, evaluate_batch, native_batch_evaluator_for,
)
from universal_userio.search import (FUZZY_PAGE, _distance, _fuzzy_score,
                                     _query_native_fuzzy_score, normalize)


N = 1000
REPEATS = 5
TOKENS = tuple(normalize("маяк архипелаг café").split())
SEEN = set(range(0, N, 29))
EXACT_CONVERSATIONS = {"already-exact"}
BODIES = (
    "маяк архипелаг café",
    "маек архипелаг café",
    "маяк архипелок café",
    "маяк архипелаг cafe",
    "маяк архипелаг cafe\u0301",
    "маяк неизвестно café",
    "маек архипелок café",
    "посторонний текст",
)


def make_pages():
    rows = []
    for i in range(N):
        # Repeated query words are intentional: production Python's cached
        # distance calculations benefit from repeated candidate words.
        text = BODIES[i % len(BODIES)]
        if i % 4 == 0:
            text += f" предмет{i:04d} факт{i % 17}"
        if i % 13 == 0:
            text += " " + "длинныйтекст " * 640  # >8 KiB normalized body
        if i % 7 == 0:
            text += " сообщение 世界 и ёлка"
        conversation = "already-exact" if i % 31 == 0 else f"fixture-{i % 173}"
        rows.append((i, conversation, normalize(text)))
    return [rows[i:i + FUZZY_PAGE] for i in range(0, len(rows), FUZZY_PAGE)]


def make_unique_pages():
    # Same row eligibility and query, but a unique candidate of a relevant
    # lexical length in every row. No repeated-result fixture advantage.
    return [[(row_id, conversation, normalize(f"маек архипелаг café з{row_id:04d}"))
             for row_id, conversation, _ in page] for page in make_pages()]


def eligible(page):
    return [(row_id, text) for row_id, conversation, text in page
            if row_id not in SEEN and conversation not in EXACT_CONVERSATIONS]


def row_scores(pages, evaluator=None, *, use_query_cache=False):
    # One fresh Python cache per query, shared across all four pages, as in
    # search_conversations. No warming persists between timed queries.
    near = lru_cache(maxsize=32768)(_distance)
    native_score = _query_native_fuzzy_score(evaluator) if use_query_cache else None
    scores = []
    for page in pages:
        for row_id, text in eligible(page):
            score = _fuzzy_score(TOKENS, text, text.split(), evaluator=evaluator,
                                 near=near, native_score=native_score)
            scores.append((row_id, score))
    return scores, near.cache_info()


def prepared_input(text):
    # Diagnostic mirror of _fuzzy_score's native lexical preparation. The
    # compiled gate below compares every payload to that actual consumer.
    exact = [token in text for token in TOKENS]
    lengths = {length for token, matched in zip(TOKENS, exact) if not matched
               for length in range(max(0, len(token) - 2), len(token) + 3)}
    candidates = sorted({word for word in text.split() if len(word) in lengths})
    return {"tokens": list(TOKENS), "exact": exact, "words": candidates}


def checked_score(result):
    if type(result) is not dict or set(result) != {"score"}:
        raise CoreBindingError()
    score = result["score"]
    if score is not None and (type(score) is not int or score <= 0
                              or score == 99 or score > 2 * len(TOKENS)):
        raise CoreBindingError()
    return score


def diagnostic_batch_scores(pages, evaluate_many):
    scores = []
    for page in pages:
        rows = eligible(page)
        if not rows:
            continue
        calls = [("search.fuzzy_score", prepared_input(text)) for _, text in rows]
        results = evaluate_batch(evaluate_many, calls)
        scores.extend((row_id, checked_score(result))
                      for (row_id, _), result in zip(rows, results, strict=True))
    return scores


def rotated_medians(cases, repeats=REPEATS, clock=perf_counter):
    samples = {name: [] for name, _ in cases}
    for _, run in cases:
        run()  # warm each full workload, but its per-query cache remains local
    for i in range(repeats):
        start = i % len(cases)
        for name, run in cases[start:] + cases[:start]:
            before = clock()
            result = run()
            samples[name].append((clock() - before) * 1000)
            del result
    return {name: (median(values), min(values), max(values))
            for name, values in samples.items()}


def test_page_workload_is_bounded_shared_cache_and_mixed_outcomes():
    pages = make_pages()
    assert len(pages) == 4 and [len(p) for p in pages] == [250] * 4
    flat = [row for page in pages for row in page]
    assert len(flat) == len({row[0] for row in flat}) == N
    assert max(len(row[2].encode("utf-8")) for row in flat) >= 8192
    assert any("世界" in row[2] for row in flat)
    eligible_ids = [row_id for page in pages for row_id, _ in eligible(page)]
    assert 0 < len(eligible_ids) < N
    assert set(eligible_ids).isdisjoint(SEEN)
    expected, cache = row_scores(pages)
    assert [row_id for row_id, _ in expected] == eligible_ids
    assert cache.hits > 0 and cache.misses > 0
    assert any(score is None for _, score in expected)
    assert any(score == 1 for _, score in expected)
    assert any(score and score > 1 for _, score in expected)
    # Verify normalized equivalent Unicode (composed/decomposed input).
    assert normalize(BODIES[0]) == normalize(BODIES[4])


def test_preparation_diagnostic_matches_actual_row_consumer_inputs():
    captured = []
    def capture(raw):
        request = json.loads(raw)
        captured.append((request["operation"], request["input"]))
        return json.dumps({"version": 1, "request_id": request["request_id"],
                           "ok": True, "result": {"score": None}}).encode()
    pages = make_pages()
    row_scores(pages, capture)
    assert captured == [("search.fuzzy_score", prepared_input(text))
                        for page in pages for _, text in eligible(page)]


def test_rotated_medians_warm_every_case_and_rotate_all_measurements():
    order = []
    cases = tuple((name, lambda name=name: order.append(name)) for name in ("a", "b", "c"))
    # Each duration is an exact millisecond. Deterministic clock, no timing threshold.
    clock = iter(i / 1000 for i in range(18)).__next__
    results = rotated_medians(cases, repeats=3, clock=clock)
    assert order == ["a", "b", "c", "a", "b", "c", "b", "c", "a", "c", "a", "b"]
    assert set(results) == {"a", "b", "c"}
    for middle, low, high in results.values():
        assert low <= middle <= high
        assert middle == pytest.approx(1.0)


@pytest.mark.skipif(os.environ.get("USERIO_TEST_NATIVE_CORE") != "1",
                    reason="compiled release extension gate")
def test_page_search_parity_and_diagnostic_medians(monkeypatch, capsys):
    import _userio_core

    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    selected = configured_read_evaluator()
    companion = native_batch_evaluator_for(selected)
    assert selected is _userio_core.evaluate and companion is _userio_core.evaluate_batch
    pages = make_pages()
    expected, cache = row_scores(pages)
    assert row_scores(pages, selected)[0] == expected
    assert row_scores(pages, selected, use_query_cache=True)[0] == expected
    assert diagnostic_batch_scores(pages, companion) == expected

    unique = make_unique_pages()
    unique_expected, _ = row_scores(unique)
    assert row_scores(unique, selected)[0] == unique_expected
    assert row_scores(unique, selected, use_query_cache=True)[0] == unique_expected
    cases = (
        ("PythonCachedRow", lambda: row_scores(pages)),
        ("RustSelectedRow", lambda: row_scores(pages, selected, use_query_cache=True)),
        ("RustUncachedRowDiagnostic", lambda: row_scores(pages, selected)),
        ("RustUnselectedPageBatchDiagnostic", lambda: diagnostic_batch_scores(pages, companion)),
    )
    results = rotated_medians(cases)
    unique_results = rotated_medians((
        ("PythonCachedRow", lambda: row_scores(unique)),
        ("RustSelectedRow", lambda: row_scores(unique, selected, use_query_cache=True)),
        ("RustUncachedRowDiagnostic", lambda: row_scores(unique, selected)),
    ))
    with capsys.disabled():
        print(f"fuzzy page diagnostic: {N} candidates, {len(expected)} eligible, "
              f"{len(pages)} pages; Python cache hits={cache.hits}, misses={cache.misses}; "
              f"median of {REPEATS} warmed/rotated runs, no SQL/provider/deadline")
        print("fuzzy page timings " + " ".join(
            f"{name}={middle:.3f}ms[{low:.3f},{high:.3f}]"
            for name, (middle, low, high) in results.items()))
        print("fuzzy unique timings " + " ".join(
            f"{name}={middle:.3f}ms[{low:.3f},{high:.3f}]"
            for name, (middle, low, high) in unique_results.items()))


def test_query_memo_reuses_only_complete_validated_payloads_and_fixed_evaluator():
    from universal_userio.search import _query_native_fuzzy_score
    calls = []

    def evaluate(raw):
        request = json.loads(raw)
        calls.append(request["input"])
        # Deterministic output fixture; compiled scorer parity is tested separately.
        return json.dumps({"version": 1, "request_id": request["request_id"],
                           "ok": True, "result": {"score": 1}}).encode()

    memo = _query_native_fuzzy_score(evaluate)
    assert memo(evaluate, ("alpha", "beta"), (False, True), ("alpah",)) == 1
    assert memo(evaluate, ("alpha", "beta"), (False, True), ("alpah",)) == 1
    assert len(calls) == 1
    # Include token order, exact flags, and candidate payload in the key.
    assert memo(evaluate, ("beta", "alpha"), (True, False), ("alpah",)) == 1
    assert memo(evaluate, ("alpha", "beta"), (False, False), ("alpah",)) == 1
    assert memo(evaluate, ("alpha", "beta"), (False, True), ("alpaa",)) == 1
    assert len(calls) == 4
    with pytest.raises(CoreBindingError):
        memo(lambda _: b"", ("alpha", "beta"), (False, True), ("alpah",))
    # A new query receives a fresh memo, even for the same selected evaluator.
    second = _query_native_fuzzy_score(evaluate)
    assert second(evaluate, ("alpha", "beta"), (False, True), ("alpah",)) == 1
    assert len(calls) == 5


def test_query_memo_never_caches_failed_response_and_bypasses_large_keys():
    from universal_userio.search import _query_native_fuzzy_score
    calls = []

    def evaluate(raw):
        request = json.loads(raw)
        calls.append(request)
        return json.dumps({"version": 1, "request_id": request["request_id"],
                           "ok": True, "result": {"score": 0 if len(calls) == 1 else 1}}).encode()

    memo = _query_native_fuzzy_score(evaluate)
    args = (("alpha",), (False,), ("alpah",))
    with pytest.raises(CoreBindingError):
        memo(evaluate, *args)
    assert memo(evaluate, *args) == 1
    assert memo(evaluate, *args) == 1
    assert len(calls) == 2
    large = tuple(f"a{i:04d}" for i in range(65))
    assert memo(evaluate, ("alpha",), (False,), large) == 1
    assert memo(evaluate, ("alpha",), (False,), large) == 1
    assert len(calls) == 4

def test_query_memo_reuses_repeated_rows_but_not_unique_prepared_payloads():
    calls = []

    def evaluate(raw):
        request = json.loads(raw)
        calls.append(request["input"])
        return json.dumps({"version": 1, "request_id": request["request_id"],
                           "ok": True, "result": {"score": None}}).encode()

    pages = make_pages()
    uncached, _ = row_scores(pages, evaluate)
    eligible_count = len(uncached)
    assert eligible_count == len(calls) == 934
    calls.clear()
    cached, _ = row_scores(pages, evaluate, use_query_cache=True)
    assert cached == uncached
    expected_keys = {json.dumps(prepared_input(text), sort_keys=True)
                     for page in pages for _, text in eligible(page)}
    assert len(calls) == len(expected_keys) == 13

    unique = make_unique_pages()
    calls.clear()
    unique_uncached, _ = row_scores(unique, evaluate)
    assert len(calls) == eligible_count
    calls.clear()
    unique_cached, _ = row_scores(unique, evaluate, use_query_cache=True)
    assert unique_cached == unique_uncached
    assert len(calls) == eligible_count  # distinct payloads must not alias


def test_query_memo_is_bounded_and_native_exceptions_remain_fail_closed():
    calls = []

    def evaluate(raw):
        request = json.loads(raw)
        calls.append(request["input"])
        if len(calls) == 1:
            raise RuntimeError("synthetic native failure")
        return json.dumps({"version": 1, "request_id": request["request_id"],
                           "ok": True, "result": {"score": None}}).encode()

    memo = _query_native_fuzzy_score(evaluate)
    first = (("alpha",), (False,), ("a0000",))
    with pytest.raises(CoreBindingError):
        memo(evaluate, *first)
    assert memo(evaluate, *first) is None
    assert memo(evaluate, *first) is None
    assert len(calls) == 2  # success, including None, is reusable; failure is not
    for i in range(1, 257):
        assert memo(evaluate, ("alpha",), (False,), (f"a{i:04d}",)) is None
    assert len(calls) == 258
    assert memo(evaluate, *first) is None
    assert len(calls) == 259  # oldest of 257 entries evicted from the 256-entry bound


def test_explicit_evaluator_preserves_repeated_selected_score_calls():
    from universal_userio.search import _selected_query_native_fuzzy_score
    calls = []

    def evaluate(raw):
        request = json.loads(raw)
        calls.append(request["input"])
        return json.dumps({"version": 1, "request_id": request["request_id"],
                           "ok": True, "result": {"score": 1}}).encode()

    from types import SimpleNamespace
    import sys
    from unittest.mock import patch
    with patch.dict(sys.modules, {"_userio_core": SimpleNamespace(
            __name__="_userio_core", evaluate=evaluate)}):
        native_score = _selected_query_native_fuzzy_score(evaluate)
    assert native_score is None
    for _ in range(2):
        assert _fuzzy_score(["alpha"], "alpah", ["alpah"], evaluator=evaluate,
                            native_score=native_score) == 1
    assert len(calls) == 2 and calls[0] == calls[1]


def test_memory_selected_search_uses_same_query_cache_scope():
    import runpy
    from pathlib import Path
    memory = runpy.run_path(str(Path(__file__).resolve().parents[1] /
                                "scripts/measure_native_core_memory.py"))
    calls = []

    def rows(*args, **kwargs):
        calls.append(kwargs)
        return ([(1, 1)], None)

    assert memory["search_row_workload"]({"row_scores": rows}, [], object(),
                                          "search_selected_rows") == [(1, 1)]
    assert memory["search_row_workload"]({"row_scores": rows}, [], None,
                                          "search_python_cached_rows") == [(1, 1)]
    assert calls == [{"use_query_cache": True}, {"use_query_cache": False}]
