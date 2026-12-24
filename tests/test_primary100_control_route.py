"""Explicit primary handoff must preserve IPC admission and never infer fallback."""
import json
import socket
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer

import pytest

from universal_userio import matrix_calls, matrix_inbound_calls
from universal_userio.agentcall_ingress import (
    AgentCallEventProjector, AgentCallRpcSubscriber, UserIOIngressClient,
)

PRIMARY100 = {"execution_host": "roomhacker-server-100", "socket_path": "/run/agentcall/control.sock"}
PRIMARY88 = {"execution_host": "roomhacker-server-88", "socket_path": "/run/agentcall/primary88/control.sock"}


@pytest.mark.parametrize("route", [PRIMARY100, PRIMARY88])
def test_both_explicit_primary_routes_agree(tmp_path, monkeypatch, route):
    config = tmp_path / "voice.json"
    config.write_text(json.dumps(route))
    config.chmod(0o600)
    monkeypatch.setattr(matrix_calls, "CONTROL_CONFIG", config)
    assert matrix_calls.control_route(required=True) == route
    assert matrix_inbound_calls.control_socket_path(config) == route["socket_path"]


@pytest.mark.parametrize("route", [
    {"execution_host": "roomhacker-server-88", "socket_path": "/run/agentcall/control.sock"},
    {"execution_host": "roomhacker-server-100", "socket_path": "/run/agentcall/primary88/control.sock"},
    {"execution_host": "roomhacker-server-88", "socket_path": "/run/agentcall/maintenance.sock"},
    {**PRIMARY100, "fallback": True},
])
def test_mismatched_and_unapproved_socket_pairs_fail_closed(tmp_path, monkeypatch, route):
    config = tmp_path / "voice.json"
    config.write_text(json.dumps(route))
    config.chmod(0o600)
    monkeypatch.setattr(matrix_calls, "CONTROL_CONFIG", config)
    with pytest.raises(PermissionError):
        matrix_calls.control_route(required=False)
    with pytest.raises(ValueError):
        matrix_inbound_calls.control_socket_path(config)


def test_local_primary_events_reach_backend_over_real_fixture_ipc(tmp_path):
    """Real Unix socket and loopback HTTP; no actual voice worker or call."""
    event_socket = str(tmp_path / "voice.sock")
    message = {"event": "ended", "callId": "synthetic-call", "accountRef": "phone-fixture"}
    requests = []
    listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    listener.bind(event_socket)
    listener.listen(1)

    def emit():
        with listener, listener.accept()[0] as connection:
            stream = connection.makefile("rb")
            request = json.loads(stream.readline())
            assert request["method"] == "events"
            connection.sendall((json.dumps({"id": request["id"], "result": {"subscribed": True}}) + "\n"
                                + json.dumps({"event": message}) + "\n").encode())

    class Ingress(BaseHTTPRequestHandler):
        def do_POST(self):
            requests.append((self.path, self.headers["Authorization"],
                             json.loads(self.rfile.read(int(self.headers["Content-Length"])))))
            self.send_response(201)
            self.end_headers()

        def log_message(self, *args):
            pass

    backend = HTTPServer(("127.0.0.1", 0), Ingress)
    backend.timeout = 3
    event_thread = threading.Thread(target=emit, daemon=True)
    http_thread = threading.Thread(target=backend.handle_request, daemon=True)
    event_thread.start()
    http_thread.start()
    stream = AgentCallRpcSubscriber(event_socket, timeout=3).events()
    try:
        projected = AgentCallEventProjector("fixture", account_ref="phone-fixture").project(next(stream))
        assert projected["direction"] == "system"
        client = UserIOIngressClient("http://127.0.0.1:" + str(backend.server_port),
                                     "fixture-only", account_id="phone-fixture")
        client.publish(projected)
        assert requests == [("/v1/messages", "Bearer fixture-only",
                             {"route_id": "phone", "account_id": "phone-fixture", "message": projected})]
    finally:
        stream.close()
        event_thread.join(timeout=3)
        http_thread.join(timeout=3)
        backend.server_close()


@pytest.mark.parametrize("kind", ["symlink", "oversized"])
def test_private_route_file_protection_is_identical(tmp_path, monkeypatch, kind):
    config = tmp_path / "route.json"
    if kind == "symlink":
        target = tmp_path / "actual.json"
        target.write_text(json.dumps(PRIMARY100))
        target.chmod(0o600)
        config.symlink_to(target)
    else:
        config.write_text(json.dumps(PRIMARY100) + " " * 4096)
        config.chmod(0o600)
    monkeypatch.setattr(matrix_calls, "CONTROL_CONFIG", config)
    with pytest.raises(PermissionError):
        matrix_calls.control_route(required=False)
    with pytest.raises(PermissionError):
        matrix_inbound_calls.control_socket_path(config)
