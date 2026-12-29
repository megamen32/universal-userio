"""A rollout stop: SIGTERM ends the real backend entry point in seconds, cleanly.

Starts the container entry point (`python -m universal_userio.container_runtime`)
with a synthetic processes.json: the real core (runtime.main), the SMS poller
blocked in a gateway read and the Gmail poller in its 60 s pause. A send is in
progress at the provider when SIGTERM arrives. No live settings or providers.
"""
from __future__ import annotations

import json
import os
import signal
import socket
import subprocess
import sys
import threading
import time

import pytest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from universal_userio.store import SQLiteUserIOStore

ROOT = Path(__file__).resolve().parents[1]
TOKEN = 'synthetic-service'
CORE = ('import runpy; import universal_userio.native_fast_agent as agent; '
        'agent.FastAgentDraftGenerator = lambda **kwargs: None; '
        'runpy.run_module("universal_userio.runtime", run_name="__main__")')


class FakeSmsGateway:
    """Inbound reads hang until the client gives up; a send takes `send_seconds`."""

    def __init__(self, send_seconds: float) -> None:
        self.sends: list[dict] = []
        self.send_started = threading.Event()
        self.inbound_waiting = threading.Event()
        gateway = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *_args) -> None:
                pass

            def reply(self, body: dict) -> None:
                raw = json.dumps(body).encode()
                self.send_response(200)
                self.send_header('Content-Type', 'application/json')
                self.send_header('Content-Length', str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def do_GET(self) -> None:
                if self.path.startswith(('/v1/inbound', '/v1/history')):
                    gateway.inbound_waiting.set()
                    time.sleep(30)
                self.reply({'messages': []})

            def do_POST(self) -> None:
                payload = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
                gateway.sends.append({'payload': payload, 'key': self.headers.get('Idempotency-Key')})
                gateway.send_started.set()
                time.sleep(send_seconds)
                self.reply({'id': 'synthetic-sms-receipt', 'status': 'accepted_by_android'})

        self.server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.server.daemon_threads = True
        self.url = f'http://127.0.0.1:{self.server.server_port}'
        threading.Thread(target=self.server.serve_forever, daemon=True).start()


def free_port() -> int:
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        return sock.getsockname()[1]


def call(base: str, path: str, body: dict | None = None, timeout: float = 15) -> dict:
    request = Request(base + path, data=None if body is None else json.dumps(body).encode(),
                      method='GET' if body is None else 'POST',
                      headers={'Authorization': f'Bearer {TOKEN}', 'Content-Type': 'application/json'})
    try:
        with urlopen(request, timeout=timeout) as response:
            return json.loads(response.read())
    except HTTPError as error:
        raise AssertionError(f'{path}: HTTP {error.code} {error.read()[:300]!r}') from None


def config(tmp_path: Path, port: int, gateway: str, drain: float) -> dict:
    python = os.environ.get('USERIO_TEST_PYTHON', sys.executable)
    base = {'PATH': os.environ['PATH'], 'PYTHONPATH': str(ROOT / 'src'), 'HOME': str(tmp_path),
            'USERIO_API_TOKEN': TOKEN, 'USERIO_INGRESS_URL': f'http://127.0.0.1:{port}'}
    core = dict(base, USERIO_DB_PATH=str(tmp_path / 'userio.sqlite3'), USERIO_PORT=str(port),
                USERIO_AI_ENDPOINT='http://127.0.0.1:1', USERIO_AI_TOKEN='fixture', USERIO_AI_MODEL='fixture',
                USERIO_OWNER_SEED_FILE=str(tmp_path / 'absent'), USERIO_RELEASE_FILE=str(tmp_path / 'absent'),
                USERIO_SMS_GATEWAY_URL=gateway, USERIO_SMS_GATEWAY_TOKEN='synthetic-gateway',
                USERIO_TELEGRAM_DELIVERY_RECONCILE_POLL_SECONDS='60',
                USERIO_SHUTDOWN_DRAIN_SECONDS=str(drain))
    (tmp_path / 'gmail-accounts.txt').write_text('')
    return {'primary': 'core', 'ready_url': f'http://127.0.0.1:{port}/v1/accounts', 'processes': [
        {'name': 'core', 'cwd': str(tmp_path), 'command': [python, '-c', CORE], 'environment': core},
        {'name': 'sms', 'cwd': str(tmp_path), 'command': [python, '-m', 'universal_userio.sms_ingress'],
         'environment': dict(base, USERIO_SMS_GATEWAY_URL=gateway, USERIO_SMS_GATEWAY_TOKEN='synthetic-gateway',
                             USERIO_SMS_POLL_INTERVAL_SECONDS='60')},
        {'name': 'gmail', 'cwd': str(tmp_path), 'command': [python, '-m', 'universal_userio.gmail_ingress'],
         'environment': dict(base, USERIO_GMAIL_ACCOUNTS_FILE=str(tmp_path / 'gmail-accounts.txt'),
                             USERIO_GMAIL_POLL_INTERVAL_SECONDS='60',
                             USERIO_HIMALAYA_CONFIG=str(tmp_path / 'absent.toml'))}]}


def wait_for(predicate, seconds: float, what: str) -> None:
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(.1)
    raise AssertionError(f'timed out waiting for {what}')


# A 2 s send finishes inside the drain; an 8 s one outlives it and is left as
# "sending" (unknown), which reconciliation reads back and never resends.
@pytest.mark.parametrize('send_seconds,drain,outcome', [(2, 3, 'approved'), (8, 1, 'sending')])
def test_sigterm_stops_backend_within_five_seconds_and_keeps_the_running_send(
        tmp_path, send_seconds, drain, outcome):
    gateway = FakeSmsGateway(send_seconds)
    port = free_port()
    base = f'http://127.0.0.1:{port}'
    # The SMS account exists before start, as on a host with a registered phone.
    SQLiteUserIOStore(tmp_path / 'userio.sqlite3').register_account(
        account_id='sms:native', provider='sms', display_name='synthetic phone', can_read=True,
        can_reply=True, credential_ref='sms-native:default')
    (tmp_path / 'processes.json').write_text(json.dumps(config(tmp_path, port, gateway.url, drain)))
    status = tmp_path / 'status.json'
    log = (tmp_path / 'supervisor.log').open('w')
    python = os.environ.get('USERIO_TEST_PYTHON', sys.executable)
    supervisor = subprocess.Popen(
        [python, '-m', 'universal_userio.container_runtime', '--config', str(tmp_path / 'processes.json'),
         '--status', str(status)],
        env={'PATH': os.environ['PATH'], 'PYTHONPATH': str(ROOT / 'src')},
        stdout=log, stderr=subprocess.STDOUT)
    send: dict = {}
    try:
        def all_running() -> bool:
            try:
                rows = json.loads(status.read_text())['processes']
            except (OSError, ValueError, KeyError):
                return False
            return len(rows) == 3 and all(row['running'] for row in rows)
        wait_for(all_running, 40, 'core, sms and gmail to run')
        wait_for(gateway.inbound_waiting.is_set, 10, 'the SMS poller to block in a gateway read')
        time.sleep(1)  # Gmail finished its first cycle and is inside its 60 s pause.

        accepted = call(base, '/v1/messages', {'route_id': 'sms', 'account_id': 'sms:native', 'message': {
            'schema': 'universal.inbox.message.v1', 'source': 'sms', 'message_id': 'synthetic-sms-1',
            'sender': '+15550000001', 'body': 'synthetic question'}})
        draft = call(base, '/v1/messages/prepare', {'conversation_id': accepted['conversation_id'],
                                                    'text': 'synthetic answer',
                                                    'request_id': 'synthetic-stop-answer-0001'})

        def approve() -> None:
            try:
                send['result'] = call(base, f"/v1/drafts/{draft['draft_id']}/approve", {})
            except Exception as error:  # The assertion below reports it.
                send['error'] = repr(error)
        approver = threading.Thread(target=approve)
        approver.start()
        wait_for(lambda: gateway.send_started.is_set() or not approver.is_alive(), 10, 'the send to reach the provider')
        assert gateway.send_started.is_set(), send

        started = time.monotonic()
        supervisor.send_signal(signal.SIGTERM)
        try:
            code = supervisor.wait(timeout=5)
        except subprocess.TimeoutExpired:
            code = None
        elapsed = time.monotonic() - started
        approver.join(10)
    finally:
        if supervisor.poll() is None:
            supervisor.kill()
            supervisor.wait()
        log.close()
    output = (tmp_path / 'supervisor.log').read_text()
    assert code == 0, f'exit={code} after {elapsed:.1f}s\n{output[-4000:]}'
    stopped = {row['process']: row['returncode'] for row in map(json.loads, (
        line for line in output.splitlines() if line.startswith('{"process"'))) if row.get('state') == 'stopped'}
    assert stopped == {'core': 0, 'sms': 0, 'gmail': 0}, output[-4000:]
    # The running send is finished exactly once, never lost or repeated.
    assert len(gateway.sends) == 1, gateway.sends
    assert gateway.sends[0]['key'] == draft['draft_id']
    store = SQLiteUserIOStore(tmp_path / 'userio.sqlite3')
    assert store.draft(draft['draft_id']).status == outcome
    if outcome == 'approved':
        assert send.get('result', {}).get('status') == 'approved', send
    gateway.server.shutdown()
