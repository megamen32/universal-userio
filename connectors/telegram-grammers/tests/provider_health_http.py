"""Actual authenticated capabilities HTTP against a verified, disconnectable fake provider.

Only a private loopback server, synthetic account, and canned native state/self
RPCs are used. Never invoke real Telegram, history, sends or read ACKs.
"""
import json
import os
from pathlib import Path
import selectors
import subprocess
import tempfile
import time
import urllib.error
import urllib.request

from universal_userio.store import SQLiteUserIOStore


def wait_status(read, status, reason=None, *, timeout=38):
    deadline = time.monotonic() + timeout
    while True:
        body = read()
        health = body.get("provider_health")
        assert health is not None, "disconnected verified connector still advertises download with no provider health evidence"
        assert body["version"] == 1
        assert {"channels.read", "download", "history.refresh"} <= set(body["capabilities"]), body
        if health.get("status") == status and (reason is None or health.get("reason") == reason):
            return health
        assert time.monotonic() < deadline, (status, reason, health)
        time.sleep(0.2)


with tempfile.TemporaryDirectory() as directory:
    root = Path(directory)
    db, token, calls, mode = (root / name for name in ("store.sqlite", "token", "calls", "health"))
    token.write_text("synthetic-health-token")
    mode.write_text("up")
    store = SQLiteUserIOStore(db)
    account = "telegram:123"
    store.register_account(account_id=account, provider="telegram", display_name="Test owner",
                           can_read=True, can_reply=False, credential_ref="unused")
    env = dict(os.environ, USERIO_CONNECTOR_DB=str(db), USERIO_CONNECTOR_USER=store.owner().user_id,
               USERIO_CONNECTOR_ACCOUNT=account, USERIO_CONNECTOR_TOKEN_FILE=str(token),
               USERIO_CONNECTOR_ADDR="127.0.0.1:0", USERIO_TEST_INVOCATIONS=str(calls),
               USERIO_TEST_PROVIDER_HEALTH=str(mode))
    process = subprocess.Popen([os.environ["TELEGRAM_VERIFIED_FIXTURE_BINARY"]],
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    try:
        with selectors.DefaultSelector() as ready:
            ready.register(process.stdout, selectors.EVENT_READ)
            assert ready.select(timeout=10), "fixture did not start"
        address = process.stdout.readline().strip()
        assert address, "fixture returned no address"
        url = "http://" + address + "/v1/capabilities"

        def read(auth=True, opt_in=True):
            headers = {"Authorization": "Bearer synthetic-health-token"} if auth else {}
            if opt_in:
                headers["X-UserIO-Provider-Health"] = "1"
            request = urllib.request.Request(url, headers=headers)
            started = time.monotonic()
            with urllib.request.urlopen(request, timeout=5) as response:
                body = json.load(response)
            assert time.monotonic() - started < 2, "capability discovery blocked on health probe"
            return body

        baseline = calls.read_text()
        try:
            read(False)
            raise AssertionError("unauthenticated capability request accepted")
        except urllib.error.HTTPError as error:
            assert error.code == 401
        assert calls.read_text() == baseline, "unauthorized request triggered provider RPC"
        ordinary = read(opt_in=False)
        assert "provider_health" not in ordinary and calls.read_text() == baseline
        initial = read()
        assert "download" in initial["capabilities"]
        # Old connector is already falsely healthy after authenticated native
        # startup. Flip the provider, not the HTTP listener or verified handle.
        if "provider_health" in initial:
            wait_status(read, "healthy")
        mode.write_text("down")
        failed = wait_status(read, "degraded", "provider_unavailable")
        assert failed["status"] != "healthy"
        assert process.poll() is None, "probe killed the verified actor"
        mode.write_text("up")
        wait_status(read, "healthy")
        # An independently stalled provider request is bounded and classified
        # as degraded, not proof that the owner needs a restart.
        mode.write_text("timeout")
        wait_status(read, "degraded", "probe_timeout")
        assert process.poll() is None
        mode.write_text("up")
        wait_status(read, "healthy")
        print("PASS: verified provider loss/recovery and bounded timeout; capabilities unchanged; no provider ACK")
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=8)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)
