#!/usr/bin/env python3
"""Hosted synthetic exact text-search path comparison, not full UserIO.

The Python worker uses the existing legacy exact text path: raw normalization,
scope, FTS SQL selecting live rows, and actual _hit/routing/display projection.
The native worker is the actual private exact composition (including its
stricter second live reread/revalidation). Do not manufacture equivalent work
on the legacy side. Intentional stale/unsupported differences run separately
without timing; only cases with equal ordered outputs enter speed comparison.

No public listener, credentials, real data, attachment search, fuzzy/semantic
coverage, or whole-server performance claims. Fixtures are fixed in the tree.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sqlite3
import statistics
import subprocess
import sys
import tempfile
from threading import RLock
import time

ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ROOT / "rust/userio-read-store/tests/fixtures"
MARKER = "USERIO_SEARCH_BENCH_JSON="
NATIVE_TEST = "search_exact_bench::hosted_exact_text_search_process"
WORKLOADS = ("reference", "scaled")
REPEATS = (1, 7)
SAMPLES = 3


def require(condition, label):
    if not condition:
        raise RuntimeError(label)


def canonical(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False)


def sha(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def comparable(case):
    return case.get("native_error") is None and case.get("expected_native") == case.get("expected_python")


def select_cases(workload):
    files = ("search_exact_bench_cases.json",) if workload == "scaled" else (
        "search_exact_composition.json", "search_exact_composition_filters.json",
    )
    cases = [case for file in files for case in json.loads((FIXTURES / file).read_text())]
    if workload == "reference":
        cases = [case for case in cases if comparable(case)]
    elif workload == "reference-differences":
        cases = [case for case in cases if not comparable(case)]
    elif workload != "scaled":
        raise RuntimeError("unknown workload")
    require(bool(cases), "empty benchmark workload")
    return cases


def fixture(workload):
    # The worker always uses the checked-out source and fixed fictional SQL.
    # No path or database selection comes from user or environment input.
    sys.path.insert(0, str(ROOT / "src"))
    from universal_userio.store import SQLiteUserIOStore
    store = SQLiteUserIOStore.__new__(SQLiteUserIOStore)
    store._lock = RLock()
    store._in_memory = True
    store._core_read_evaluator = None
    store._connection = sqlite3.connect(":memory:")
    store._connection.row_factory = sqlite3.Row
    store._connection.executescript((FIXTURES / "search_exact_composition.sql").read_text())
    if workload == "scaled":
        store._connection.executescript((FIXTURES / "search_exact_bench_scale.sql").read_text())
    store._connection.execute("PRAGMA query_only=ON")
    return store


def legacy_page(store, case):
    from universal_userio.search import normalize, _message_scope, _fts_terms, _exact_message_rows, _hit
    # Same exact text branch as search_messages; coverage/fuzzy/semantic and
    # HTTP/auth are outside this comparison. The legacy query already reads
    # live message rows; do not add a native-only second query to its timing.
    normalized = normalize(case["query"])[:256]
    tokens = normalized.split()
    if not tokens or len(normalized) < 2:
        return []
    exact, _ = _fts_terms(tokens, evaluator=None)
    require(bool(exact), "non-indexed workload must not enter timing")
    where, args = _message_scope(
        store, user_id=case["owner"], source=case["source"],
        account_ref=case["account_ref"], conversation_ids=case["conversation_ids"] or [],
    )
    with store._read_connection() as db:
        rows = _exact_message_rows(
            store, where, args, tokens, offset=case["offset"], limit=case["limit"],
            db=db, exact_match=exact, include_attachments=False,
        )
    return [_hit(store, case["owner"], dict(row), kind="exact", score=1.0,
                 base_url=case["base_url"]) for row in rows]


def checked_legacy_pass(store, cases, measured_calls=None):
    result = []
    for case in cases:
        # Measure just the actual path call, not the reference verification or
        # report construction. Child process wall/RSS includes all work.
        start = time.perf_counter_ns() if measured_calls is not None else None
        rows = legacy_page(store, case)
        if measured_calls is not None:
            measured_calls.append(time.perf_counter_ns() - start)
        if "expected_python" in case:
            require(rows == case["expected_python"], f"legacy reference changed: {case['name']}")
        if "expected_count" in case:
            require(len(rows) == case["expected_count"], f"scale count changed: {case['name']}")
        result.append({"name": case["name"], "rows": rows})
    return result


def python_worker(workload, repeat, measure):
    require(repeat in REPEATS and (workload != "reference-differences" or (repeat == 1 and not measure)), "invalid repeat or timing for non-comparable cases")
    start = time.perf_counter_ns() if measure else None
    cases = select_cases(workload)
    store = fixture(workload)
    setup_ns_diagnostic = time.perf_counter_ns() - start if measure else None
    try:
        measured_calls = [] if measure else None
        first = None
        for _ in range(repeat):
            result = checked_legacy_pass(store, cases, measured_calls)
            require(first is None or first == result, "legacy repeat changed ordered results")
            first = result
        if measure:
            require(len(measured_calls) == repeat * len(cases), "missing measured path call")
        search_ns = sum(measured_calls) if measure else None
        return {"workload": workload, "repeat": repeat, "queries": repeat * len(cases),
                "setup_ns_diagnostic": setup_ns_diagnostic, "search_ns": search_ns, "sqlite": sqlite3.sqlite_version,
                "results": first}
    finally:
        store._connection.close()


def parse_worker(stdout, workload, repeat, measure):
    lines = [line.split(MARKER, 1)[1] for line in stdout.splitlines() if MARKER in line]
    require(len(lines) == 1, "actual worker result missing or duplicated")
    payload = json.loads(lines[0])
    cases = select_cases(workload)
    require(payload["workload"] == workload and payload["repeat"] == repeat, "worker workload mismatch")
    require(payload["queries"] == repeat * len(cases), "worker query count mismatch")
    require([row["name"] for row in payload["results"]] == [case["name"] for case in cases], "worker case order mismatch")
    if measure:
        require(isinstance(payload["setup_ns_diagnostic"], int) and payload["setup_ns_diagnostic"] > 0, "missing diagnostic setup measurement")
        require(isinstance(payload["search_ns"], int) and payload["search_ns"] > 0, "missing path measurement")
    else:
        require(payload["setup_ns_diagnostic"] is None and payload["search_ns"] is None, "untimed verification emitted timing")
    require(bool(payload["sqlite"]), "missing linked SQLite identity")
    return payload


def run_process(binary, language, workload, repeat, measure):
    env = {"PATH": os.defpath, "LC_ALL": "C.UTF-8", "PYTHONHASHSEED": "0"}
    if language == "python":
        command = [sys.executable, "-I", str(Path(__file__).resolve()), "--worker",
                   "--workload", workload, "--repeat", str(repeat)]
        if measure:
            command.append("--measure")
    else:
        env.update(USERIO_SEARCH_BENCH_WORKLOAD=workload, USERIO_SEARCH_BENCH_REPEAT=str(repeat),
                   USERIO_SEARCH_BENCH_MEASURE="1" if measure else "0")
        command = [str(binary), "--ignored", "--exact", NATIVE_TEST, "--nocapture", "--test-threads=1"]
    with tempfile.TemporaryDirectory(prefix="native-text-path-bench-") as tmp:
        rss_file = Path(tmp) / "rss.txt"
        if measure:
            command = ["/usr/bin/time", "-f", "%M", "-o", str(rss_file), *command]
        start = time.perf_counter_ns() if measure else None
        run = subprocess.run(command, cwd=tmp, env=env, capture_output=True, text=True, timeout=180, check=True)
        elapsed = time.perf_counter_ns() - start if measure else None
        payload = parse_worker(run.stdout, workload, repeat, measure)
        if measure:
            peak = int(rss_file.read_text().strip())
            require(peak > 0, "missing measured child peak RSS")
            return payload, {"wall_ns": elapsed, "peak_rss_kib": peak,
                             "setup_ns_diagnostic": payload["setup_ns_diagnostic"], "search_ns": payload["search_ns"]}
        return payload, None


def verify_differences(binary):
    workload = "reference-differences"
    python, _ = run_process(binary, "python", workload, 1, False)
    native, _ = run_process(binary, "native", workload, 1, False)
    notes = []
    for case, py, rs in zip(select_cases(workload), python["results"], native["results"]):
        require(py == {"name":case["name"], "rows":case["expected_python"]}, "legacy difference drift")
        if case.get("native_error") is not None:
            require(rs == {"name":case["name"], "error":case["native_error"]}, "native refusal drift")
            reason = "unsupported native HTML; not timed"
        else:
            require(rs == {"name":case["name"], "rows":case["expected_native"]}, "native narrower result drift")
            require(py != rs, "non-comparable case unexpectedly equal")
            reason = "native live revalidation/no-backfill differs from legacy; not timed"
        notes.append({"case": case["name"], "reason": reason, "legacy_count":len(py["rows"]),
                      "native_count":len(rs["rows"]) if "rows" in rs else None})
    return notes


def verify_comparable(binary):
    # Both actual workers run without any timer before the very first timed
    # subprocess. This independently established ordered result is the only
    # parity reference for every sample and both repeat counts.
    references = {}
    for workload in WORKLOADS:
        python, _ = run_process(binary, "python", workload, 1, False)
        native, _ = run_process(binary, "native", workload, 1, False)
        require(python["results"] == native["results"], f"untimed ordered exact output mismatch: {workload}")
        references[workload] = python["results"]
    return references


def benchmark(binary):
    require(sys.platform.startswith("linux") and Path("/usr/bin/time").is_file(), "hosted Linux GNU time required")
    binary = binary.resolve(strict=True)
    require("release" in binary.parts and os.access(binary, os.X_OK), "release test binary required")
    with binary.open("rb") as stream:
        require(stream.read(4) == b"\x7fELF", "actual compiled Linux test binary required")
    binary_sha = sha(binary)
    differences = verify_differences(binary)
    references = verify_comparable(binary)
    reports = []
    for workload in WORKLOADS:
        for repeat in REPEATS:
            samples = {"python": [], "native": []}
            identities = {}
            reference = references[workload]
            for sample in range(SAMPLES):
                # Alternate execution order to reduce systematic warm host bias.
                order = ("python", "native") if sample % 2 == 0 else ("native", "python")
                for language in order:
                    payload, metric = run_process(binary, language, workload, repeat, True)
                    current = payload["results"]
                    require(current == reference, f"ordered exact output mismatch: {workload}/{repeat}/{language}")
                    identities.setdefault(language, payload["sqlite"])
                    require(identities[language] == payload["sqlite"], "SQLite identity drift")
                    samples[language].append(metric)
            require(reference is not None, "no actual comparison")
            digest = hashlib.sha256(canonical(reference).encode("utf-8")).hexdigest()
            reports.append({"boundary":"synthetic private indexed exact text-search path, not whole server",
                            "workload":workload,"repeat":repeat,"queries_per_process":repeat*len(select_cases(workload)),
                            "ordered_result_sha256":digest,"result_rows_per_pass":sum(len(r["rows"]) for r in reference),
                            "sqlite":identities,"samples":samples,
                            "median":{name:{metric:statistics.median(sample[metric] for sample in values)
                                            for metric in ("wall_ns","peak_rss_kib","setup_ns_diagnostic","search_ns")}
                                      for name,values in samples.items()}})
    require(sha(binary) == binary_sha, "compiled native benchmark binary changed")
    source_revision = subprocess.check_output(["git","-C",str(ROOT),"rev-parse","HEAD"],text=True).strip()
    fixture_names = ("search_exact_composition.sql","search_exact_composition.json",
                     "search_exact_composition_filters.json",
                     "search_exact_bench_scale.sql","search_exact_bench_cases.json")
    print(canonical({"source_revision":source_revision,"native_binary_sha256":binary_sha,
                     "runner_sha256":sha(__file__),"python_version":sys.version,
                     "fixture_sha256":{name:sha(FIXTURES/name) for name in fixture_names},
                     "legacy_path":"actual exact candidate SQL selects live rows then _hit",
                     "native_path":"actual private exact candidate + stricter live reread and projection",
                     "intentional_noncomparable":differences,"comparisons":reports,
                     "speed_gate":False,"server_acceptance":False}))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native-test-bin", type=Path)
    parser.add_argument("--worker", action="store_true")
    parser.add_argument("--measure", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--workload", choices=(*WORKLOADS, "reference-differences"))
    parser.add_argument("--repeat", type=int, choices=REPEATS)
    args = parser.parse_args()
    if args.worker:
        require(args.native_test_bin is None and args.workload is not None and args.repeat is not None, "invalid worker arguments")
        print(MARKER+canonical(python_worker(args.workload,args.repeat,args.measure)))
    else:
        require(args.native_test_bin is not None and args.workload is None and args.repeat is None and not args.measure, "actual native test binary required")
        benchmark(args.native_test_bin)


if __name__ == "__main__":
    main()
