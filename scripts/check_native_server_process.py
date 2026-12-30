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


def request(port, method, path, status, expected, *, host=None):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
    try:
        headers = {"Connection": "close", "Accept": "application/json"}
        if host is not None:
            headers["Host"] = host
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


def smoke(binary):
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
        with stderr.open("wb") as errors:
            process = subprocess.Popen(
                [tracer, "-f", "-qq", "-s", "4096", "-e", "trace=execve,execveat", "-o", str(trace), str(binary), "--port", "0"],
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
    digest = hashlib.sha256()
    with binary.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    print(json.dumps({
        "binary_sha256": digest.hexdigest(),
        "process_native_elf": True, "execve_count": 1, "libpython_mapped": False,
        "health": health, "readiness": readiness,
        "protected_routes_not_activated": True, "graceful_sigterm": True,
        "userio_data_read_parity": "pending: no admitted fixture-backed data route in this transport slice",
    }, sort_keys=True))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    smoke(parser.parse_args().binary)


if __name__ == "__main__":
    main()
