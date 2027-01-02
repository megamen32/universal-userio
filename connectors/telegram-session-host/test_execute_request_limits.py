"""The public execute route keeps the same bounded request contract as an account."""
import http.client
import json
import os
import socket
import subprocess
import time

import pytest

from test_profile import ACCOUNT, Host, serve


@pytest.fixture
def connector_port(tmp_path):
    host = serve(Host())
    base = f"http://127.0.0.1:{host.server_port}"
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    names = ("HOST_TOKEN_FILE", "INBOUND_TOKEN_FILE", "CONNECTOR_TOKEN_FILE")
    for name in names:
        (tmp_path / name).write_text(name)
    env = dict(os.environ, HOST_URL=base, HOST_ACCOUNT="fixture", ACCOUNT_REF=ACCOUNT,
               USERIO_URL=base, PORT=str(port), CLAIMS=str(tmp_path / "claims"),
               **{name: str(tmp_path / name) for name in names})
    proc = subprocess.Popen(["target/debug/telegram-session-host"], env=env)
    try:
        for _ in range(100):
            try:
                status, _ = request(port, "/v1/capabilities")
                if status == 200:
                    break
            except OSError:
                time.sleep(.05)
        else:
            pytest.fail("fixture connector did not become ready")
        yield port
    finally:
        proc.kill()
        proc.wait()
        host.shutdown()
        host.server_close()


def request(port, path, body=None, *, chunked=False):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    try:
        conn.request("GET" if body is None else "POST", path, body=body,
                     headers={"Authorization": "Bearer CONNECTOR_TOKEN_FILE",
                              "Content-Type": "application/json"},
                     encode_chunked=chunked)
        result = conn.getresponse()
        return result.status, result.read()
    finally:
        conn.close()


@pytest.mark.parametrize("kind", ["oversized", "unknown_length"])
def test_execute_refuses_unbounded_body_before_routing(connector_port, kind):
    small = b'{"version":1,"request_id":"fixture","account_ref":"telegram:missing"}'
    status, data = request(connector_port, "/v1/execute", small)
    assert status == 200 and json.loads(data)["error"] == {"code": "unknown", "effect": "none"}

    if kind == "oversized":
        # The connector advertises at most 16 MiB of file data plus base64 and
        # framing; 24 MiB exceeds the documented request envelope.
        body = b'{"account_ref":"telegram:missing","padding":"' + b"x" * (24 * 1024 * 1024) + b'"}'
        status, _ = request(connector_port, "/v1/execute", body)
    else:
        status, _ = request(connector_port, "/v1/execute", iter([small]), chunked=True)
    assert status == 404
