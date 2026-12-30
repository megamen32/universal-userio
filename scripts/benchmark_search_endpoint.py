"""Synthetic message-search HTTP benchmark, never a production database probe.

With --standalone-binary PATH, launches the supplied native executable from
an isolated temporary directory for each case. Its normal readiness, runtime
identity and authenticated MCP search must work; no fallback is permitted.
Without that option, the Rust binding comparison is diagnostic only. Each case opens a fresh copy of the exact SQLite
snapshot. "Cold" means first request after a fresh store/server, NOT cold OS
page cache. The warm median excludes the first request and all failures abort.
The HTTP benchmark measures the public default compact MCP response. Wire
byte counts are actual response-body bytes, not expanded or direct JSON sizes.
Profile timings are diagnostic exclusive *self* times on a separate direct
call; do not subtract them from HTTP wall time or treat them as whole phases.
"""
from __future__ import annotations

import argparse
import cProfile
from contextlib import contextmanager
import hashlib
from http.client import HTTPConnection
import io
import json
import os
from pathlib import Path
import pstats
import re
import secrets
import select
import shutil
import sqlite3
from statistics import median
import subprocess
import sys
import tempfile
from threading import Thread
from http.server import ThreadingHTTPServer
import time
from urllib.parse import urlsplit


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


def signature(payload, *, compact=False):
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
    # Coverage age is clock-dependent. Preserve every other field in the
    # structured response, including all hit contents, ordered results,
    # links, unknown/new fields, semantic status and pagination.
    coverage = {key: {k: v for k, v in value.items() if k != "age_seconds"}
                if isinstance(value, dict) else value for key, value in coverage.items()}
    keys = ("source", "account_ref", "conversation_id", "message_id", "match_type")
    common = {}
    if compact and "results_common" in payload:
        common = payload["results_common"]
        if (not isinstance(common, dict) or not common or len(rows) < 3
                or {"id", "conversation_id", "message_id", "chat_id"} & common.keys()):
            raise ValueError("invalid compact search common fields")
    identities = []
    for row in rows:
        if not isinstance(row, dict):
            raise ValueError("invalid search hit")
        if common.keys() & row.keys():
            raise ValueError("conflicting compact search common fields")
        # Only the result list's own common fields participate. Keep an
        # omitted account as None, not an inferred empty account: the full
        # Python reference must independently prove that omission is valid.
        fields = {**common, **row}
        identity = [fields.get(k) for k in keys]
        for index, part in enumerate(identity):
            if compact and index == 1 and keys[index] not in fields:
                continue
            if not isinstance(part, str):
                raise ValueError("missing hit identity")
        if not identity[2] or not identity[3]:
            raise ValueError("missing hit identity")
        identities.append(identity)
    if len({tuple(row[:4]) for row in identities}) != len(identities):
        raise ValueError("duplicate search hits")
    # Sorting object keys does not reorder hit arrays or mask missing fields;
    # canonical JSON also distinguishes booleans from numeric fields. The
    # measured HTTP wall time has already ended before this comparison.
    response = json.dumps({**payload, "coverage": coverage}, sort_keys=True,
                          ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    return {"count": len(rows), "ids": identities, "coverage": coverage,
            "response_json": response, "representation": "compact" if compact else "full"}


def validate_compact_identities(full_ids, wire_ids):
    """Match compact IDs against independently validated full Python rows."""
    if len(full_ids) != len(wire_ids):
        raise ValueError("compact search identity count mismatch")
    for full, wire in zip(full_ids, wire_ids):
        if (len(full) != 5 or len(wire) != 5
                or not all(isinstance(part, str) for part in full)):
            raise ValueError("invalid full search identity witness")
        # The public transport may omit an empty account_ref, but only the
        # independently expected full row can establish that it was empty.
        observed = list(wire)
        if observed[1] is None and full[1] == "":
            observed[1] = ""
        if list(full) != observed:
            raise ValueError("compact search identity mismatch")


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
        if left["signature"].get("representation") == "compact":
            if "full_ids" not in left:
                raise ValueError("missing full search identity witness: " + case)
            try:
                validate_compact_identities(left["full_ids"], right["signature"]["ids"])
            except ValueError as error:
                raise ValueError("search parity mismatch: " + case) from error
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
        fixture_nonce = secrets.token_hex(8)
        for i in range(noise_rows + MATCHES * 2):
            prefix = "exact" if i < MATCHES else "attachment" if i < MATCHES * 2 else "noise"
            message_id = f"{prefix}-{i}"
            body = "архипелаг" if prefix == "exact" else "обычное письмо"
            service.receive(InboxMessage("sms", message_id, "synthetic-peer-" + fixture_nonce + "-" + str(i % 11),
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


def loopback_request(base, path, *, method="GET", body=None, headers=None, timeout=30):
    """No proxies, DNS name, automatic redirects or arbitrary target."""
    endpoint = urlsplit(base)
    if (endpoint.scheme != "http" or endpoint.hostname != "127.0.0.1"
            or endpoint.username is not None or endpoint.password is not None
            or endpoint.path or endpoint.query or endpoint.fragment
            or not endpoint.port or endpoint.netloc != f"127.0.0.1:{endpoint.port}"):
        raise ValueError("isolated IPv4 loopback endpoint required")
    connection = HTTPConnection("127.0.0.1", endpoint.port, timeout=timeout)
    try:
        connection.request(method, path, body=body, headers=headers or {})
        response = connection.getresponse()
        raw = response.read(2 * 1024 * 1024 + 1)
        if len(raw) > 2 * 1024 * 1024:
            raise ValueError("benchmark response exceeded limit")
        return response.status, raw
    finally:
        connection.close()


def read_http(base, args):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                       "params": {"name": TOOL, "arguments": args}}).encode()
    headers = {"Authorization": "Bearer " + TOKEN, "Content-Type": "application/json",
               "Accept": "application/json, text/event-stream", "MCP-Protocol-Version": "2026-07-28",
               "Mcp-Method": "tools/call", "Mcp-Name": TOOL, "Origin": base}
    before = time.perf_counter()
    status, raw = loopback_request(base, "/mcp", method="POST", body=body, headers=headers)
    if status != 200:
        raise ValueError(f"HTTP search failed: {status}")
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
    return wall, signature(result.get("structuredContent"), compact=True), len(raw)


def profile_search(store, args, expected):
    from universal_userio.mcp_compaction import compact_tool_result
    from universal_userio.search_surface import search_tool_response
    profile = cProfile.Profile()
    profile.enable()
    try:
        result = search_tool_response(store, args, user_id=store._user(None))
    finally:
        profile.disable()
    # First validate the original complete response, independently of any
    # compact wire omissions, then project its public transport representation.
    full = signature(result)
    validate_compact_identities(full["ids"], expected["ids"])
    before = time.perf_counter()
    compacted = compact_tool_result(TOOL, result)
    compact_seconds = time.perf_counter() - before
    before = time.perf_counter()
    encoded = json.dumps(compacted, ensure_ascii=False)
    json_seconds = time.perf_counter() - before
    if signature(compacted, compact=True) != expected:
        raise ValueError("direct profile and HTTP search differ")
    stats = pstats.Stats(profile, stream=io.StringIO()).stats
    binding_calls = sum(value[1] for (filename, _, name), value in stats.items()
                        if Path(filename).name == "rust_core_binding.py" and name == "evaluate_result")
    return ({**partition_profile(stats), "binding_calls": binding_calls,
             "compact_s": compact_seconds, "json_s": json_seconds,
             "json_bytes": len(encoded.encode())}, full["ids"])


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
                result = sample_case(base, number, case, repeats)
                result["profile"], result["full_ids"] = profile_search(
                    store, arguments(case), result["signature"])
                return result
            finally:
                server.shutdown()
                server.server_close()
                thread.join()
        finally:
            store.close()


def sample_case(base, number, case, repeats):
    args = arguments(case)
    cold, expected, cold_bytes = read_http(base, args)
    prefix = "attachment" if case == "attachment" else "exact"
    ids = {identity[3] for identity in expected["ids"]}
    first = MATCHES if prefix == "attachment" else 0
    expected_ids = {f"{prefix}-{i}" for i in range(first, first + MATCHES)}
    if ids != expected_ids or expected["coverage"]["text"]["messages"] != number:
        raise ValueError("fixture expectations failed: " + case)
    scores, wire_bytes = [], []
    for _ in range(repeats):
        elapsed, actual, size = read_http(base, args)
        if actual != expected:
            raise ValueError("warm search parity mismatch: " + case)
        scores.append(elapsed)
        wire_bytes.append(size)
    return {"cold_s": cold, "warm_median_s": median(scores), "warm_samples_s": scores,
            "cold_wire_bytes": cold_bytes, "warm_wire_bytes": wire_bytes,
            "signature": expected, "profile": None}


def sha256_file(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def validate_native_binary(path):
    binary = Path(path).resolve(strict=True)
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise ValueError("native executable required")
    with binary.open("rb") as stream:
        magic = stream.read(4).hex()
    # ELF and Mach-O (including universal images). Refuse shell/Python
    # scripts as public benchmark executables; the test double is internal.
    if magic not in {"7f454c46", "feedface", "cefaedfe", "feedfacf", "cffaedfe",
                     "cafebabe", "bebafeca", "cafebabf", "bfbafeca"}:
        raise ValueError("native executable image required")
    return binary


def await_loopback_banner(process, timeout=10):
    deadline = time.monotonic() + timeout
    output = bytearray()
    while len(output) <= 256:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([process.stdout], [], [], remaining)[0]:
            raise RuntimeError("standalone startup banner timed out")
        chunk = os.read(process.stdout.fileno(), 257 - len(output))
        if not chunk:
            raise RuntimeError("standalone exited before listener identity")
        output.extend(chunk)
        if b"\n" in output:
            line = output.split(b"\n", 1)[0].rstrip(b"\r")
            found = re.fullmatch(rb"USERIO_NATIVE_LISTEN=127[.]0[.]0[.]1:([1-9][0-9]{0,4})", line)
            if not found or int(found[1]) > 65535:
                raise RuntimeError("invalid standalone listener identity")
            return f"http://127.0.0.1:{int(found[1])}"
    raise RuntimeError("invalid standalone listener identity")


def check_standalone_ready(base):
    status, raw = loopback_request(base, "/healthz", timeout=5)
    if status != 200:
        raise RuntimeError(f"standalone identity check failed: HTTP {status}")
    health = json.loads(raw)
    if not isinstance(health, dict) or health.get("service") != "userio-native-server" or health.get("status") != "ok":
        raise RuntimeError("standalone service identity mismatch")
    status, raw = loopback_request(base, "/readyz", timeout=5)
    if status != 200:
        raise RuntimeError(f"standalone readiness failed: HTTP {status}")
    ready = json.loads(raw)
    if not isinstance(ready, dict) or ready.get("status") not in {"ready", "ok"}:
        raise RuntimeError("standalone readiness failed: not ready")


@contextmanager
def standalone_endpoint(binary, snapshot):
    """Launch only a fresh local child, with ordinary runtime configuration.

    No endpoint URL is accepted. Do not copy ambient tokens, connector configs,
    Python binding switches or HOME; only the synthetic DB/token are provided.
    """
    with tempfile.TemporaryDirectory(prefix="userio-bench-native-") as directory:
        root = Path(directory)
        local = root / "copy.sqlite3"
        shutil.copyfile(snapshot, local)
        if sha256_file(local) != sha256_file(snapshot):
            raise RuntimeError("synthetic snapshot copy mismatch")
        environment = {"PATH": os.defpath, "LC_ALL": "C.UTF-8", "HOME": str(root),
                       "XDG_CONFIG_HOME": str(root), "XDG_DATA_HOME": str(root),
                       "XDG_STATE_HOME": str(root), "XDG_CACHE_HOME": str(root),
                       "TMPDIR": str(root), "USERIO_DB_PATH": str(local),
                       "USERIO_API_TOKEN": TOKEN}
        process = subprocess.Popen([str(binary), "--port", "0"], cwd=root, env=environment,
                                   stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                   stderr=subprocess.DEVNULL)
        drain = None
        try:
            base = await_loopback_banner(process)
            # Listen banner is bounded; discard any later non-sensitive logs
            # so the child's stdout cannot fill its pipe during a benchmark.
            def discard_output():
                while process.stdout.read(4096):
                    pass
            drain = Thread(target=discard_output, daemon=True)
            drain.start()
            check_standalone_ready(base)
            if process.poll() is not None:
                raise RuntimeError("standalone exited before search")
            yield base
            if process.poll() is not None:
                raise RuntimeError("standalone exited during search")
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=3)
            if drain is not None:
                drain.join(timeout=3)
            process.stdout.close()


def standalone_worker(snapshot, noise_rows, repeats, binary):
    result = {}
    number = noise_rows + MATCHES * 2
    for case in CASES:
        with standalone_endpoint(binary, snapshot) as base:
            # There is no Python store/handler/evaluator fallback here. Native
            # internal phase timings remain unknown until instrumented there.
            result[case] = sample_case(base, number, case, repeats)
    return result


def worker(snapshot, noise_rows, repeats, mode):
    return {case: run_case(snapshot, noise_rows + MATCHES * 2, case, mode, repeats) for case in CASES}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--noise-rows", type=int, default=120)
    parser.add_argument("--repeats", type=int, default=5)
    mode_group = parser.add_mutually_exclusive_group()
    mode_group.add_argument("--python-only", action="store_true", help="diagnostic only, no Rust claim")
    mode_group.add_argument("--standalone-binary", type=Path, help="fresh native HTTP/MCP process vs Python HTTP")
    parser.add_argument("--worker", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--mode", choices=("python", "rust"), help=argparse.SUPPRESS)
    options = parser.parse_args()
    if not 0 <= options.noise_rows <= 5000 or not 1 <= options.repeats <= 30:
        parser.error("bounded synthetic workload required")
    if (options.worker and (not options.mode or options.python_only or options.standalone_binary)
            or options.mode and not options.worker):
        parser.error("invalid internal worker invocation")
    if options.worker:
        os.environ["USERIO_CORE_READ_VALIDATION"] = options.mode
        cases = worker(options.worker, options.noise_rows, options.repeats, options.mode)
        native_sha = None
        if options.mode == "rust":
            import _userio_core
            native_sha = hashlib.sha256(Path(_userio_core.__file__).read_bytes()).hexdigest()
        print(json.dumps({"cases": cases, "native_module_sha256": native_sha}))
        return
    binary = validate_native_binary(options.standalone_binary) if options.standalone_binary else None
    binary_sha = sha256_file(binary) if binary else None
    os.environ["USERIO_CORE_READ_VALIDATION"] = "python"
    with tempfile.TemporaryDirectory(prefix="userio-search-bench-") as directory:
        snapshot = build_fixture(Path(directory) / "fixture.sqlite3", options.noise_rows)
        digest = sha256_file(snapshot)
        reports = {}
        native_sha = None
        for mode in ("python",) if options.python_only or binary else ("python", "rust"):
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
            if sha256_file(snapshot) != digest:
                raise ValueError("synthetic snapshot changed")
        if binary:
            reports["rust_standalone"] = standalone_worker(snapshot, options.noise_rows, options.repeats, binary)
            if sha256_file(snapshot) != digest or sha256_file(binary) != binary_sha:
                raise ValueError("benchmark snapshot or executable changed")
            comparison = compare_cases(reports["python"], reports["rust_standalone"])
            boundary = "separately launched native HTTP/MCP executable vs Python HTTP/MCP"
        elif options.python_only:
            comparison = None
            boundary = "Python-only HTTP/MCP diagnostic"
        else:
            comparison = compare_cases(reports["python"], reports["rust"])
            boundary = "Python HTTP/MCP route, selected pure core binding (diagnostic)"
        print(json.dumps({
            "boundary": boundary,
            "cold_definition": "first request on fresh store/server, OS cache not flushed",
            "snapshot_sha256": digest, "native_module_sha256": native_sha,
            "standalone_executable_sha256": binary_sha, "reports": reports,
            "comparison": comparison,
        }, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
