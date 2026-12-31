#!/usr/bin/env python3
"""Hosted Linux acceptance for the *real* standalone Rust transport binary.

Python is only this external test controller. The service runs from a fresh
empty directory, without Python on PATH or inherited application environment.
The real native service's initial transport has no admitted UserIO data route;
health/readiness and refusal checks here are not full UserIO read parity.
Requires an existing strace on the hosted runner; never installs tooling or
uses production accounts, database, environment, URLs or provider endpoints.
"""

import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import selectors
import shutil
import signal
import sqlite3
import subprocess
import tempfile
import time

LISTEN = re.compile(rb"USERIO_NATIVE_LISTEN=127\.0\.0\.1:([0-9]{1,5})\r?\n")
EXEC = re.compile(r"\bexecve(?:at)?\(")


def require(condition, reason):
    if not condition:
        raise AssertionError(reason)


def wait_for_listener(process, deadline):
    data = b""
    with selectors.DefaultSelector() as selector:
        selector.register(process.stdout, selectors.EVENT_READ)
        while time.monotonic() < deadline:
            if process.poll() is not None:
                raise AssertionError("native service exited before listener readiness")
            if not selector.select(max(0, deadline - time.monotonic())):
                break
            chunk = os.read(process.stdout.fileno(), 4096)
            if not chunk:
                break
            data += chunk
            require(len(data) <= 8192, "unexpectedly large startup output")
            match = LISTEN.fullmatch(data)
            if match:
                port = int(match.group(1))
                require(1 <= port <= 65535, "invalid bound loopback port")
                return port
    raise AssertionError("no exact loopback listener readiness announcement")


def children(pid):
    child_ids = set()
    for task in Path(f"/proc/{pid}/task").iterdir():
        child_file = task / "children"
        try:
            child_ids.update(int(value) for value in child_file.read_text().split())
        except FileNotFoundError:
            continue  # a service thread may exit during this read
    return child_ids


def native_child(tracer_pid, binary):
    descendants = children(tracer_pid)
    require(len(descendants) == 1, "tracer must have exactly one service child")
    pid = next(iter(descendants))
    require(os.path.samefile(f"/proc/{pid}/exe", binary), "service executable differs from exact native binary")
    maps = Path(f"/proc/{pid}/maps").read_text()
    require("libpython" not in maps.lower(), "service mapped a Python runtime")
    require(not children(pid), "service created a child process")
    return pid


def request(port, method, path, status, expected, *, host=None, authorization=None):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
    try:
        headers = {"Connection": "close", "Accept": "application/json"}
        if host is not None:
            headers["Host"] = host
        if authorization is not None:
            headers["Authorization"] = authorization
        connection.request(method, path, headers=headers)
        response = connection.getresponse()
        require(response.status == status, f"{method} {path}: expected HTTP {status}, got {response.status}")
        require(response.getheader("Content-Type", "").split(";", 1)[0].strip().lower() == "application/json", f"{path}: expected JSON content type")
        require(response.getheader("Cache-Control") == "no-store", f"{path}: expected no-store")
        require(response.getheader("X-Content-Type-Options") == "nosniff", f"{path}: expected nosniff")
        require(response.getheader("Access-Control-Allow-Origin") is None, f"{path}: unexpected CORS allowance")
        expected_allow = ("GET" if path in {"/healthz", "/readyz"} else "") if status == 405 else None
        require(response.getheader("Allow") == expected_allow, f"{path}: unexpected Allow header")
        data = response.read(16_385)
        require(len(data) <= 16_384, f"{path}: response exceeded acceptance bound")
        value = json.loads(data)
        require(isinstance(value, dict) and value == expected, f"{path}: unexpected exact JSON contract")
        return value
    finally:
        connection.close()


def verify_exec_trace(trace_path, binary):
    # strace follows threads and children, including transient subprocesses.
    # Every additional exec attempt is a failure, even a failed Python launch.
    trace = trace_path.read_text()
    execs = [line for line in trace.splitlines() if EXEC.search(line)]
    require(len(execs) == 1, f"expected one service execve, found {len(execs)}")
    expected = f"execve({json.dumps(str(binary))},"
    require(expected in execs[0] and re.search(r"= 0\s*$", execs[0]), "trace does not prove exact native service execve")


def configured_fixture(scratch):
    """Use exactly the existing synthetic schema; no deployed files or tokens."""
    database = scratch / "configured.sqlite"
    schema_path = Path(__file__).resolve().parents[1] / "rust/userio-read-store/tests/fixtures/core_read_schema.json"
    with sqlite3.connect(database) as db:
        for table in json.loads(schema_path.read_text()):
            db.executescript(table["ddl"])
        db.executescript("""
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
        CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
            revoked_at REAL, kind TEXT NOT NULL, token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
        CREATE TABLE oauth_sessions(session_hash BLOB PRIMARY KEY,user_id TEXT NOT NULL,expires_at REAL NOT NULL);
        INSERT INTO users VALUES('fictional-configured-owner','fictional-owner','owner'),
                                ('fictional-other-owner','fictional-other','owner');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-configured-owner');
        INSERT INTO user_preferences VALUES
            ('fictional-configured-owner','auto_read','false',0),
            ('fictional-configured-owner','capability:read','0',0),
            ('fictional-other-owner','auto_read','true',0);
        """)
    database.chmod(0o600)
    return database


def configured_requests(port):
    auth = "Bearer fictional-native-raw"
    route = "/v1/connection-principal"
    request(port, "GET", route, 200,
            {"user_id": "fictional-configured-owner", "username": "fictional-owner", "can_manage": False},
            authorization=auth)
    request(port, "GET", "/v1/preferences/reading", 200, {"auto_read": False}, authorization=auth)
    for wrong in (None, "Bearer fictional-wrong"):
        request(port, "GET", route, 503, {"error": "read service unavailable"}, authorization=wrong)
    request(port, "POST", route, 403, {"error": "forbidden"}, authorization=auth)


def smoke(binary, configured=False):
    binary = binary.resolve(strict=True)
    require(binary.is_file() and os.access(binary, os.X_OK), "expected actual compiled executable")
    with binary.open("rb") as stream:
        require(stream.read(4) == b"\x7fELF", "not a Linux native ELF executable")
    tracer = shutil.which("strace")
    require(tracer is not None, "existing strace required for exec-lifetime proof; no install or fallback")
    with tempfile.TemporaryDirectory(prefix="userio-native-transport-") as temp:
        scratch = Path(temp)
        trace = scratch / "exec.trace"
        stderr = scratch / "stderr.txt"
        empty_path = scratch / "empty-path"
        empty_path.mkdir()
        env = {"PATH": str(empty_path), "HOME": str(scratch), "LANG": "C", "LC_ALL": "C"}
        args = ["--port", "0"]
        if configured:
            database = configured_fixture(scratch)
            before = database.read_bytes()
            args = ["--configured-metadata", *args]
            # Missing auth must fail closed even with a valid selected fixture.
            missing_auth = subprocess.run([str(binary), *args], cwd=scratch,
                env={**env, "USERIO_DB_PATH": str(database)}, capture_output=True, timeout=5)
            require(missing_auth.returncode != 0 and not LISTEN.search(missing_auth.stdout),
                    "configured mode accepted missing authentication selection")
            env.update(USERIO_DB_PATH=str(database), USERIO_API_TOKEN="fictional-native-raw", USERIO_INBOUND_CONNECTORS="[]")
        with stderr.open("wb") as errors:
            process = subprocess.Popen(
                [tracer, "-f", "-qq", "-s", "4096", "-e", "trace=execve,execveat", "-o", str(trace), str(binary), *args],
                cwd=scratch, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                stderr=errors, start_new_session=True,
            )
            pid = None
            requested_stop = False
            forced_stop = False
            try:
                port = wait_for_listener(process, time.monotonic() + 8)
                pid = native_child(process.pid, binary)
                health = request(port, "GET", "/healthz", 200, {"status": "ok", "service": "userio-native-server"})
                readiness = request(port, "GET", "/readyz", 503, {"status": "unavailable", "error": "dependencies_unavailable"})
                if configured:
                    configured_requests(port)
                else:
                    request(port, "GET", "/v1/conversations", 404, {"error": "route_not_available"})
                    request(port, "GET", "/mcp", 404, {"error": "route_not_available"})
                    request(port, "POST", "/healthz", 405, {"error": "method_not_allowed"})
                    request(port, "POST", "/readyz", 405, {"error": "method_not_allowed"})
                    request(port, "POST", "/v1/accounts", 405, {"error": "method_not_allowed"})
                    # Still connected only to loopback; verify the exact host gate.
                    request(port, "GET", "/healthz", 400, {"error": "local_request_required"}, host="other.invalid")
                require(native_child(process.pid, binary) == pid, "native process changed during HTTP checks")
            finally:
                if pid is not None and process.poll() is None:
                    try:
                        os.kill(pid, signal.SIGTERM)
                        requested_stop = True
                    except ProcessLookupError:
                        pass
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    forced_stop = True
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=5)
                process.stdout.close()
            require(requested_stop and not forced_stop and process.returncode == 0,
                    "native listener did not exit cleanly after SIGTERM")
        verify_exec_trace(trace, binary)
        if configured:
            require(database.read_bytes() == before, "configured read process mutated fixture")
    digest = hashlib.sha256()
    with binary.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    print(json.dumps({
        "binary_sha256": digest.hexdigest(),
        "process_native_elf": True, "execve_count": 1, "libpython_mapped": False,
        "health": health, "readiness": readiness,
        "protected_routes_not_activated": not configured, "graceful_sigterm": True,
        "userio_data_read_parity": ("configured synthetic owner metadata read/refusal passed; full parity pending" if configured
            else "pending: no admitted fixture-backed data route in this transport slice"),
    }, sort_keys=True))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--configured", action="store_true", help="exercise explicit fixture-owned configured transport")
    args = parser.parse_args()
    smoke(args.binary, args.configured)


if __name__ == "__main__":
    main()
