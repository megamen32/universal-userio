"""SIGKILL at three send moments never sends twice and never leaves a draft "sending"."""

from __future__ import annotations

import hashlib
import json
import os
import signal
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

import pytest


_BACKEND = r"""
import json
import os
import signal
import sys
import time
from universal_userio.channels.whatsapp import WhatsAppBridgeClient
from universal_userio.contracts import InboxMessage
from universal_userio.delivery_reconciliation import TelegramDeliveryReconciliationWorker
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore

class Generator:
    def suggest(self, *, conversation_id, latest_message):
        return "synthetic reply"

db, provider, phase, result_path = sys.argv[1:5]
store = SQLiteUserIOStore(db)
service = UserIOService(store, Generator(), None,
                        whatsapp_outbox=WhatsAppBridgeClient(provider, token="synthetic"))
owner = store.default_user_id
account = "whatsapp:100:account-1"

if phase == "setup":
    store.register_account(account_id=account, provider="whatsapp", display_name="fixture",
                           can_read=True, can_reply=True,
                           credential_ref="whatsapp-qr:account-1")
    conversation_id, _ = service.receive(
        InboxMessage("whatsapp", "incoming-1", "peer", "hello", 1.0, peer_id="peer"),
        route_id="whatsapp", account_ref=account)
    draft = service.propose(conversation_id, InboxMessage(
        "whatsapp", "incoming-1", "peer", "hello", 1.0, peer_id="peer"))
    with open(result_path, "w", encoding="utf-8") as output:
        json.dump({"draft_id": draft.id}, output)
    store.close()
    raise SystemExit(0)

with open(result_path, encoding="utf-8") as source:
    draft_id = json.load(source)["draft_id"]

if phase == "before_provider":
    original = service._prepare_claimed_draft
    def prepare(draft, *, user_id, expected_snapshot=None):
        send = original(draft, user_id=user_id, expected_snapshot=expected_snapshot)
        def killed_send():
            os.kill(os.getpid(), signal.SIGKILL)
        return killed_send
    service._prepare_claimed_draft = prepare
    service.approve(draft_id, user_id=owner)
elif phase == "after_accept":
    def killed_commit(*args, **kwargs):
        os.kill(os.getpid(), signal.SIGKILL)
    service._commit_accepted_draft = killed_commit
    service.approve(draft_id, user_id=owner)
elif phase == "reconcile_read":
    # The background worker blocks on the provider read-back; the test kills it there.
    # Its clock is past the first scheduled check so the read starts now.
    TelegramDeliveryReconciliationWorker(service, clock=lambda: time.time() + 100.0).run_once()
elif phase == "reconcile":
    # A restarted backend runs the same background worker. The fake clock jumps
    # past every lease and retry delay, so its full schedule runs in seconds.
    now = [time.time() + 1000.0]
    worker = TelegramDeliveryReconciliationWorker(service, clock=lambda: now[0])
    checks = 0
    while checks < 20 and store.draft(draft_id, user_id=owner).status in {"sending", "pending"}:
        checks += worker.run_once()
        now[0] += 10_000.0
    draft = store.draft(draft_id, user_id=owner)
    with open(result_path, "w", encoding="utf-8") as output:
        json.dump({"status": draft.status, "receipt": draft.receipt, "checks": checks}, output)
    store.close()
else:
    raise SystemExit("unknown phase")
"""

class ProviderState:
    def __init__(self, queryable: bool):
        self.queryable = queryable
        self.receives = 0
        self.requests = []
        self.sent = None
        self.read_started = threading.Event()
        self.allow_read = threading.Event()

class ProviderHandler(BaseHTTPRequestHandler):
    state: ProviderState
    def log_message(self, *_args):
        pass
    def _reply(self, status, value):
        body = json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def do_POST(self):
        length = int(self.headers["Content-Length"])
        payload = json.loads(self.rfile.read(length))
        self.state.receives += 1
        self.state.requests.append(payload)
        self.state.sent = payload
        self._reply(200, {"messageId": "MSG-ORIGINAL-001"})
    def do_GET(self):
        self.state.read_started.set()
        self.state.allow_read.wait(timeout=10)
        if self.state.queryable:
            sent = self.state.sent
            if sent is None:
                self._reply(404, {"error": "journal unavailable"})
                return
            query = parse_qs(urlsplit(self.path).query)
            self._reply(200, {
                "attempt_id": query.get("attempt_id", [""])[0],
                "account_ref": query.get("account_ref", [""])[0],
                "chat_id": query.get("chat_id", [""])[0],
                "state": "sent",
                "message_id": "MSG-ORIGINAL-001",
                "body_sha256": hashlib.sha256(
                    sent.get("message", "").encode()).hexdigest(),
                "reply_id": "",
            })
        else:
            self._reply(404, {"error": "journal unavailable"})

def run_backend(db, provider, phase, result_path):
    return subprocess.Popen(
        [sys.executable, "-c", _BACKEND, db, provider, phase, result_path],
        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
        env={**os.environ, "PYTHONPATH": os.pathsep.join(sys.path)},
    )

def wait_for_exit(process):
    process.wait(timeout=10)
    return process.returncode

@pytest.mark.parametrize("queryable", [True, False])
def test_kill_points_preserve_one_original_send(tmp_path, queryable):
    state = ProviderState(queryable)
    class Handler(ProviderHandler):
        pass
    Handler.state = state
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    provider = f"http://127.0.0.1:{server.server_port}"
    try:
        for phase in ("before_provider", "after_accept", "reconcile_read"):
            db = str(tmp_path / f"{queryable}-{phase}.sqlite3")
            marker = str(tmp_path / f"{queryable}-{phase}.json")
            setup = run_backend(db, provider, "setup", marker)
            assert wait_for_exit(setup) == 0, setup.stderr.read().decode()
            if phase == "reconcile_read":
                accepted = run_backend(db, provider, "after_accept", marker)
                assert accepted.wait(timeout=10) == -signal.SIGKILL
                state.read_started.clear()
            crashed = run_backend(db, provider, phase, marker)
            if phase == "reconcile_read":
                assert state.read_started.wait(timeout=10)
                crashed.kill()
                crashed.wait(timeout=10)
            else:
                assert crashed.wait(timeout=10) == -signal.SIGKILL
            assert state.receives == (0 if phase == "before_provider" else 1)
            state.allow_read.set()
            recovered = run_backend(db, provider, "reconcile", marker)
            assert recovered.wait(timeout=10) == 0, recovered.stderr.read().decode()
            result = json.loads(open(marker, encoding="utf-8").read())
            # The owner sees sent or unknown; nothing stays "sending" for ever.
            should_deliver = queryable and phase in ("after_accept", "reconcile_read")
            if should_deliver:
                assert result["status"] == "approved", result
                assert result["receipt"] == "MSG-ORIGINAL-001"
            else:
                assert result["status"] == "delivery_unknown", result
            # A restart must not send the approved text again.
            assert state.receives == (0 if phase == "before_provider" else 1)
            assert state.receives <= 1
            state.sent = None
            state.receives = 0
            state.requests.clear()
            state.allow_read.clear()
    finally:
        state.allow_read.set()
        server.shutdown()
        server.server_close()
        thread.join(timeout=5)
