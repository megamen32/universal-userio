"""Synthetic message-search HTTP benchmark, never a production database probe.

Compares the existing Python route with the selected Rust core binding. This is
not the standalone Rust HTTP server: the latter cannot be claimed until it
serves this search route. Each case opens a fresh copy of the exact SQLite
snapshot. "Cold" means first request after a fresh store/server, NOT cold OS
page cache. The warm median excludes the first request and all failures abort.
Profile timings are diagnostic exclusive *self* times on a separate direct
call; do not subtract them from HTTP wall time or treat them as whole phases.
"""
from __future__ import annotations

import argparse
import cProfile
import hashlib
import io
import json
import os
from pathlib import Path
import pstats
import shutil
import sqlite3
from statistics import median
import subprocess
import sys
import tempfile
from threading import Thread
from http.server import ThreadingHTTPServer
import time
import urllib.request


CASES = {
    "exact": {"query": "архипелаг", "match_type": "exact"},
    "typo": {"query": "архипилаг", "match_type": "fuzzy"},
    "attachment": {"query": "кварцитовый", "match_type": "exact"},
}
TOKEN = "synthetic-bench-only"
TOOL = "userio.channels.search"
MATCHES = 12


def arguments(case):
    return {"scope": "message", "mode": "text", "limit": 50, **CASES[case]}


def signature(payload):
    if (not isinstance(payload, dict) or payload.get("ok") is not True
            or payload.get("scope") != "message"
            or payload.get("mode_used") != "text"):
        raise ValueError("search returned an invalid success envelope")
    rows, coverage = payload.get("results"), payload.get("coverage")
    if not isinstance(rows, list) or not rows or not isinstance(coverage, dict):
        raise ValueError("missing search hits or coverage")
    text = coverage.get("text")
    if not isinstance(text, dict) or type(text.get("messages")) is not int or type(text.get("conversations")) is not int:
        raise ValueError("missing text coverage")
    # Age is clock-dependent. Preserve every other coverage field, including
    # semantic/scope counts if present, plus ordered source-qualified hit IDs.
    coverage = {key: {k: v for k, v in value.items() if k != "age_seconds"}
                if isinstance(value, dict) else value for key, value in coverage.items()}
    keys = ("source", "account_ref", "conversation_id", "message_id", "match_type")
    identities = []
    for row in rows:
        identity = [row.get(k) for k in keys]
        if not all(isinstance(part, str) for part in identity) or not identity[2] or not identity[3]:
            raise ValueError("missing hit identity")
        identities.append(identity)
    if len({tuple(row[:4]) for row in identities}) != len(identities):
        raise ValueError("duplicate search hits")
    return {"count": len(rows), "ids": identities, "coverage": coverage}


def partition_profile(stats):
    buckets = {k: 0.0 for k in ("sqlite_self_s", "coverage_self_s", "rank_self_s", "binding_self_s", "other_self_s")}
    for (filename, _, name), (_, _, self_seconds, _cumulative, _callers) in stats.items():
        # Exclusive pstats tt, not cumulative ct: nested wrappers are never
        # counted twice. SQLite includes reads made during coverage and rank.
        if ("sqlite3." in name and any("'" + method + "'" in name for method in
                                      ("execute", "executemany", "fetchone", "fetchall", "fetchmany"))):
            bucket = "sqlite_self_s"
        elif Path(filename).name == "search.py" and name in {
                "text_coverage", "search_coverage_payload", "counted"}:
            bucket = "coverage_self_s"
        elif Path(filename).name == "search.py" and name in {
                "_fuzzy_score", "_distance", "_rank_page", "_typo_score"}:
            bucket = "rank_self_s"
        elif (Path(filename).name == "rust_core_binding.py"
              or (filename == "~" and "_userio_core" in name)):
            bucket = "binding_self_s"
        else:
            bucket = "other_self_s"
        buckets[bucket] += self_seconds
    return buckets


def compare_cases(python, rust):
    if set(python) != set(rust):
        raise ValueError("different case sets")
    ratios = {}
    for case in python:
        left, right = python[case], rust[case]
        if left["signature"] != right["signature"]:
            raise ValueError("search parity mismatch: " + case)
        ratios[case] = {"rust_over_python_cold": right["cold_s"] / left["cold_s"],
                        "rust_over_python_warm": right["warm_median_s"] / left["warm_median_s"]}
    return ratios


def local_service(path):
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore

    class Generator:
        def propose(self, *_args, **_kwargs):
            return ""

    class Outbox:
        def send(self, *_args, **_kwargs):
            raise AssertionError("benchmark must not send")

    return UserIOService(SQLiteUserIOStore(path), Generator(), Outbox())


def build_fixture(path, noise_rows):
    from universal_userio.contracts import InboxMessage
    service = local_service(path)
    store = service._store
    try:
        for i in range(noise_rows + MATCHES * 2):
            prefix = "exact" if i < MATCHES else "attachment" if i < MATCHES * 2 else "noise"
            message_id = f"{prefix}-{i}"
            body = "архипелаг" if prefix == "exact" else "обычное письмо"
            service.receive(InboxMessage("sms", message_id, "synthetic-peer-" + str(i % 11),
                                         body, float(i + 1)), route_id="sms")
            if prefix == "attachment":
                # Real indexed attachment text, not a match in the message body.
                with store._connection:
                    store._connection.execute(
                        "INSERT INTO attachment_search_text(user_id,source,message_id,idx,text)"
                        " VALUES(?,?,?,?,?)",
                        (store._user(None), "sms", message_id, 0, "кварцитовый"))
        store.set_user_capability("download", True)
        with sqlite3.connect(path.parent / "snapshot.sqlite3") as backup:
            store._connection.backup(backup)
    finally:
        store.close()
    return path.parent / "snapshot.sqlite3"


def read_http(base, args):
    request = urllib.request.Request(base + "/mcp", method="POST",
        data=json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                         "params": {"name": TOOL, "arguments": args}}).encode(),
        headers={"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json",
                 "Accept": "application/json, text/event-stream", "MCP-Protocol-Version": "2026-07-28",
                 "Mcp-Method": "tools/call", "Mcp-Name": TOOL, "Origin": base})
    before = time.perf_counter()
    # Ignore machine proxy configuration: this is a loopback-only experiment.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(request, timeout=30) as response:
        raw = response.read()
        if response.status != 200:
            raise ValueError("HTTP search failed")
    wall = time.perf_counter() - before
    text = raw.decode("utf-8")
    if not text.lstrip().startswith("{"):
        events = [line[5:].strip() for line in text.splitlines() if line.startswith("data:")]
        if not events:
            raise ValueError("missing MCP response")
        text = events[-1]
    rpc = json.loads(text)
    result = rpc.get("result")
    if rpc.get("error") or not isinstance(result, dict) or result.get("isError") is not False:
        raise ValueError("MCP search failed")
    return wall, signature(result.get("structuredContent"))


def profile_search(store, args, expected):
    from universal_userio.search_surface import search_tool_response
    profile = cProfile.Profile()
    profile.enable()
    try:
        result = search_tool_response(store, args, user_id=store._user(None))
    finally:
        profile.disable()
    before = time.perf_counter()
    encoded = json.dumps(result, ensure_ascii=False)
    json_seconds = time.perf_counter() - before
    if signature(result) != expected:
        raise ValueError("direct profile and HTTP search differ")
    stats = pstats.Stats(profile, stream=io.StringIO()).stats
    binding_calls = sum(value[1] for (filename, _, name), value in stats.items()
                        if Path(filename).name == "rust_core_binding.py" and name == "evaluate_result")
    return {**partition_profile(stats), "binding_calls": binding_calls,
            "json_s": json_seconds, "json_bytes": len(encoded.encode())}


def run_case(snapshot, number, case, mode, repeats):
    from universal_userio.http_api import handler
    with tempfile.TemporaryDirectory(prefix="userio-bench-case-") as directory:
        local = Path(directory) / "copy.sqlite3"
        shutil.copyfile(snapshot, local)
        service = local_service(local)
        store = service._store
        try:
            evaluator = getattr(store, "_core_read_evaluator", None)
            if (mode == "python" and evaluator is not None
                    or mode == "rust" and getattr(evaluator, "__module__", None) != "_userio_core"):
                raise ValueError("selected evaluator mismatch")
            server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token=TOKEN))
            thread = Thread(target=server.serve_forever, kwargs={"poll_interval": .025}, daemon=True)
            thread.start()
            try:
                base = f"http://127.0.0.1:{server.server_port}"
                args = arguments(case)
                cold, expected = read_http(base, args)
                prefix = "attachment" if case == "attachment" else "exact"
                ids = {identity[3] for identity in expected["ids"]}
                first = MATCHES if prefix == "attachment" else 0
                expected_ids = {f"{prefix}-{i}" for i in range(first, first + MATCHES)}
                if ids != expected_ids or expected["coverage"]["text"]["messages"] != number:
                    raise ValueError("fixture expectations failed: " + case)
                scores = []
                for _ in range(repeats):
                    elapsed, actual = read_http(base, args)
                    if actual != expected:
                        raise ValueError("warm search parity mismatch: " + case)
                    scores.append(elapsed)
                return {"cold_s": cold, "warm_median_s": median(scores), "warm_samples_s": scores,
                        "signature": expected, "profile": profile_search(store, args, expected)}
            finally:
                server.shutdown()
                server.server_close()
                thread.join()
        finally:
            store.close()


def worker(snapshot, noise_rows, repeats, mode):
    return {case: run_case(snapshot, noise_rows + MATCHES * 2, case, mode, repeats) for case in CASES}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--noise-rows", type=int, default=120)
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--python-only", action="store_true", help="diagnostic only, no Rust claim")
    parser.add_argument("--worker", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--mode", choices=("python", "rust"), help=argparse.SUPPRESS)
    options = parser.parse_args()
    if not 0 <= options.noise_rows <= 5000 or not 1 <= options.repeats <= 30:
        parser.error("bounded synthetic workload required")
    if options.worker:
        os.environ["USERIO_CORE_READ_VALIDATION"] = options.mode
        cases = worker(options.worker, options.noise_rows, options.repeats, options.mode)
        native_sha = None
        if options.mode == "rust":
            import _userio_core
            native_sha = hashlib.sha256(Path(_userio_core.__file__).read_bytes()).hexdigest()
        print(json.dumps({"cases": cases, "native_module_sha256": native_sha}))
        return
    os.environ["USERIO_CORE_READ_VALIDATION"] = "python"
    with tempfile.TemporaryDirectory(prefix="userio-search-bench-") as directory:
        snapshot = build_fixture(Path(directory) / "fixture.sqlite3", options.noise_rows)
        digest = hashlib.sha256(snapshot.read_bytes()).hexdigest()
        reports = {}
        native_sha = None
        for mode in ("python",) if options.python_only else ("python", "rust"):
            child = subprocess.run([sys.executable, __file__, "--worker", str(snapshot),
                                    "--mode", mode, "--noise-rows", str(options.noise_rows),
                                    "--repeats", str(options.repeats)],
                                   capture_output=True, text=True, timeout=90)
            if child.returncode:
                raise RuntimeError(f'{mode} benchmark failed: {child.stderr[-1600:]}')
            report = json.loads(child.stdout)
            reports[mode] = report["cases"]
            if mode == "rust":
                native_sha = report["native_module_sha256"]
            if hashlib.sha256(snapshot.read_bytes()).hexdigest() != digest:
                raise ValueError("synthetic snapshot changed")
        print(json.dumps({
            "boundary": "Python HTTP/MCP route, selected pure core binding",
            "cold_definition": "first request on fresh store/server, OS cache not flushed",
            "snapshot_sha256": digest, "native_module_sha256": native_sha, "reports": reports,
            "comparison": None if options.python_only else compare_cases(reports["python"], reports["rust"]),
        }, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
