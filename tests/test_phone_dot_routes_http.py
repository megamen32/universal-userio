"""Authenticated owner-form HTTP fixtures; fictional numbers and offline Dots only."""
from __future__ import annotations

import json
import threading
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from universal_userio.contracts import InboxMessage
from universal_userio.http_api import handler
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from universal_userio.voice import agentcall_dot as dot

FIRST = "12025550123"
SECOND = "12025550124"
UNKNOWN = "12025550125"
REGISTRY = "First First 192.0.2.1:9092:9096; Second Second 192.0.2.2:9192:9196"


class Generator:
    def suggest(self, *, conversation_id: str, latest_message: InboxMessage) -> str:
        return "draft for " + latest_message.body


class Outbox:
    def __init__(self) -> None:
        self.calls = []

    def send_reply(self, **kwargs) -> str:
        self.calls.append(kwargs)
        return "event_1"


def _server(tmp_path, monkeypatch, *, configured: bool = True):
    mapping = tmp_path / "named-dot-map"
    switch = tmp_path / "incoming-dot"
    if configured:
        mapping.write_text(f"{SECOND} Second\n")
        switch.write_text("First\n")
        monkeypatch.setenv("AGENTCALL_DOTS", REGISTRY)
        monkeypatch.setenv("AGENTCALL_DOT_SWITCH", str(switch))
        monkeypatch.setenv("AGENTCALL_PHONE_DOT_MAP", str(mapping))
    else:
        monkeypatch.delenv("AGENTCALL_DOTS", raising=False)
        monkeypatch.delenv("AGENTCALL_DOT_SWITCH", raising=False)
        monkeypatch.delenv("AGENTCALL_PHONE_DOT_MAP", raising=False)
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    _other, other_token = store.create_user(
        "dot-route-user", "correct horse battery staple",
    )
    server = ThreadingHTTPServer(
        ("127.0.0.1", 0), handler(service, token="owner-token")
    )
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    return server, base, mapping, other_token


def _request(base: str, method: str, bearer: str, payload=None):
    data = None if payload is None else json.dumps(payload).encode()
    raw = Request(
        base + "/v1/phone/dot-routes", data=data, method=method,
        headers={
            **({"Authorization": f"Bearer {bearer}"} if bearer else {}),
            **({"Content-Type": "application/json"} if data else {}),
        },
    )
    try:
        with urlopen(raw) as response:
            return response.status, json.loads(response.read())
    except HTTPError as error:
        return error.code, json.loads(error.read())


def test_phone_dot_routes_http_is_owner_authenticated_and_persists_valid_map(
        tmp_path, monkeypatch) -> None:
    server, base, mapping, other_token = _server(tmp_path, monkeypatch)
    try:
        assert _request(base, "GET", "")[0] == 401
        assert _request(base, "GET", other_token)[0] == 403
        assert _request(base, "POST", other_token, {
            "routes": [{"caller": SECOND, "dot": "Second"}],
        })[0] == 403
        assert _request(base, "GET", "owner-token") == (200, {
            "configured": True,
            "routes": [{"caller": SECOND, "dot": "Second"}],
            "registered_dots": ["First", "Second"],
            "primary_dot": "First",
        })
        before = mapping.read_bytes()
        for payload in (
            {"routes": None}, {"routes": "bad"},
            {"routes": [{"caller": SECOND, "dot": "First"}]},
            {"routes": [{"caller": SECOND, "dot": "Missing"}]},
            {"routes": [{"caller": "+" + SECOND, "dot": "Second"}]},
            {"routes": [{"caller": SECOND, "dot": "Second"},
                        {"caller": UNKNOWN, "dot": "Second"}]},
        ):
            status, body = _request(base, "POST", "owner-token", payload)
            assert status == 400 and body["error"] == "phone_dot_routes_invalid"
            assert mapping.read_bytes() == before
        status, saved = _request(base, "POST", "owner-token", {
            "routes": [{"caller": SECOND, "dot": "Second"}],
        })
        assert status == 200 and saved == {
            "configured": True,
            "routes": [{"caller": SECOND, "dot": "Second"}],
            "registered_dots": ["First", "Second"],
            "primary_dot": "First",
        }
        assert mapping.read_text() == f"{SECOND} Second\n"
        assert dot.phone_dot().name == "First"
        assert dot.named_phone_dot(SECOND).name == "Second"
        assert dot.named_phone_dot(UNKNOWN) is None
        status, cleared = _request(base, "POST", "owner-token", {"routes": []})
        assert status == 200 and cleared["routes"] == []
        assert mapping.read_text() == ""
        assert dot.named_phone_dot(SECOND) is None
    finally:
        server.shutdown()
        server.server_close()


def test_phone_dot_routes_http_reports_unconfigured_map(tmp_path, monkeypatch) -> None:
    server, base, mapping, _other_token = _server(tmp_path, monkeypatch, configured=False)
    try:
        assert _request(base, "GET", "owner-token") == (200, {
            "configured": False, "routes": [],
            "registered_dots": [], "primary_dot": None,
        })
        assert _request(base, "POST", "owner-token", {
            "routes": [{"caller": SECOND, "dot": "Second"}],
        }) == (409, {"error": "phone_dot_map_unconfigured"})
        assert not mapping.exists()
    finally:
        server.shutdown()
        server.server_close()
