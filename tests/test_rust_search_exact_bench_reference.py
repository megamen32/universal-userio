"""Correctness only for the fixed Python legacy benchmark worker fixtures."""
import importlib.util
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "scripts/benchmark_exact_search_path.py"
spec = importlib.util.spec_from_file_location("exact_search_bench_reference", SCRIPT)
bench = importlib.util.module_from_spec(spec)
spec.loader.exec_module(bench)


def test_legacy_fixed_exact_benchmark_workloads():
    for workload in ("reference", "reference-differences", "scaled"):
        cases = bench.select_cases(workload)
        store = bench.fixture(workload)
        try:
            actual = bench.checked_legacy_pass(store, cases)
            assert [r["name"] for r in actual] == [c["name"] for c in cases]
            if workload == "scaled":
                assert sum(len(r["rows"]) for r in actual) == 550
            elif workload == "reference-differences":
                assert any(c.get("native_error") for c in cases)
                assert any(c.get("expected_python") != c.get("expected_native") for c in cases)
            else:
                assert all(bench.comparable(c) for c in cases)
        finally:
            store._connection.close()


def test_untimed_legacy_preflight_does_not_read_timer(monkeypatch):
    def forbidden_timer():
        raise AssertionError("untimed verification must not start a timer")
    monkeypatch.setattr(bench.time, "perf_counter_ns", forbidden_timer)
    payload = bench.python_worker("reference", 1, False)
    assert payload["setup_ns_diagnostic"] is None
    assert payload["search_ns"] is None
    assert payload["queries"] == len(bench.select_cases("reference"))


def test_preflight_control_refuses_mismatch_without_timing(monkeypatch):
    import pytest
    calls = []
    # Only exercise controller ordering/error logic; no pretend benchmark
    # measurement and no assertion about compiled native performance.
    def fake_worker(binary, language, workload, repeat, measure):
        calls.append((language, workload, repeat, measure))
        assert not measure
        rows = [{"name": "fictional", "rows": [language]}]
        return {"results": rows}, None
    monkeypatch.setattr(bench, "run_process", fake_worker)
    with pytest.raises(RuntimeError, match="untimed ordered exact output mismatch"):
        bench.verify_comparable(None)
    assert calls == [("python", "reference", 1, False), ("native", "reference", 1, False)]
