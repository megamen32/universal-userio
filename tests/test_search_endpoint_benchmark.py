from pathlib import Path
import runpy

import pytest

bench = runpy.run_path(str(Path(__file__).resolve().parents[1] / "scripts" / "benchmark_search_endpoint.py"))
signature = bench["signature"]
partition = bench["partition_profile"]
pair = bench["compare_cases"]


def result(message_id="synthetic", *, age=None):
    text = {"messages": 3, "conversations": 1, "exact": True}
    if age is not None:
        text["age_seconds"] = age
    return {"ok": True, "scope": "message", "results": [{
        "message_id": message_id, "conversation_id": "chat", "source": "sms",
        "account_ref": "fixture", "match_type": "exact",
    }], "coverage": {"text": text}, "mode_used": "text"}


def test_signature_ignores_only_coverage_age_and_rejects_empty_or_error_results():
    assert signature(result()) == signature(result(age=2))
    assert signature(result()) != signature(result("other"))
    with pytest.raises(ValueError):
        signature({"ok": True, "scope": "message", "results": [], "coverage": {}})
    with pytest.raises(ValueError):
        signature({"ok": False})


def test_disjoint_profile_uses_self_not_cumulative_and_includes_fetching():
    stats = {
        ("search.py", 1, "search_coverage_payload"): (1, 1, .2, 1.8, {}),
        ("search.py", 2, "_fuzzy_score"): (1, 1, .3, 1.6, {}),
        ("~", 0, "<method 'execute' of 'sqlite3.Connection' objects>"): (1, 1, .4, .4, {}),
        ("~", 0, "<method 'fetchall' of 'sqlite3.Cursor' objects>"): (1, 1, .5, .5, {}),
        ("wrapper.py", 3, "execute"): (1, 1, .1, .9, {}),
    }
    phases = partition(stats)
    assert phases == pytest.approx({"sqlite_self_s": .9, "coverage_self_s": .2,
                                    "rank_self_s": .3, "binding_self_s": 0.0, "other_self_s": .1})


def test_comparison_rejects_parity_failure_and_mismatched_cases():
    left = {"exact": {"signature": signature(result()), "cold_s": .2, "warm_median_s": .1}}
    right = {"exact": {"signature": signature(result()), "cold_s": .4, "warm_median_s": .2}}
    assert pair(left, right)["exact"]["rust_over_python_warm"] == 2
    with pytest.raises(ValueError):
        pair(left, {"other": right["exact"]})
    right["exact"]["signature"] = signature(result("other"))
    with pytest.raises(ValueError):
        pair(left, right)


def test_synthetic_fixture_hits_all_three_real_http_cases(tmp_path, monkeypatch):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    snapshot = bench["build_fixture"](tmp_path / "fixture.sqlite3", 4)
    original = snapshot.read_bytes()
    results = bench["worker"](snapshot, 4, 2, "python")
    assert set(results) == {"exact", "typo", "attachment"}
    for result in results.values():
        assert result["signature"]["count"] == bench["MATCHES"]
        assert len(result["warm_samples_s"]) == 2
        assert result["profile"]["sqlite_self_s"] > 0
        assert result["profile"]["binding_calls"] == 0
    assert snapshot.read_bytes() == original
