"""Account onboarding links through both MCP execution paths."""
from dataclasses import replace
from http.cookiejar import CookieJar
from http.server import ThreadingHTTPServer
import json
import threading
from urllib.parse import parse_qs, urlencode, urlsplit
from urllib.request import HTTPCookieProcessor, Request, build_opener

import pytest

from universal_userio.http_api import handler
from universal_userio.mcp_catalog import TOOL_SPECS as MODULAR_SPECS
from universal_userio.mcp_dispatch import UserIOToolDispatcher
from universal_userio.mcp_surface import TOOL_SPECS, UserIOMcpSurface
from universal_userio.mcp_transport import json_rpc_response
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


@pytest.fixture
def setup(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "accounts-add.sqlite3")
    service = UserIOService(store, object(), object())
    yield store, service
    store.close()


@pytest.mark.parametrize("dispatcher_type", [UserIOMcpSurface, UserIOToolDispatcher])
@pytest.mark.parametrize("provider,path", [
    (None, "/accounts/connect/new"),
    ("telegram", "/telegram-qr/"),
    ("whatsapp", "/accounts/connect/new?service=whatsapp"),
    ("max", "/accounts/connect/new?service=max"),
    ("vk", "/accounts/connect/new?service=vk-personal"),
    ("gmail", "/accounts/connect/new?service=gmail"),
    ("yandex", "/accounts/connect/new?service=yandex"),
    ("mail", "/accounts/connect/new?service=imap"),
    ("matrix", "/accounts/connect/new?service=matrix"),
    ("sms", "/accounts/connect/new?service=sms"),
    ("phone", "/accounts/connect/new?service=calls"),
    ("dion", "/accounts/connect/new?service=dion"),
    ("chatgpt", "/connect-mcp"),
])
def test_add_returns_stable_login_link_without_changing_accounts(setup, dispatcher_type, provider, path):
    store, service = setup
    principal = replace(store.owner(), service_account=False)
    store.register_account(account_id="telegram:12345", provider="telegram",
        display_name="Existing profile", can_read=True, can_reply=True,
        credential_ref="telegram-qr:account-1")
    before = store.accounts()
    dispatcher = dispatcher_type(store, service)
    arguments = {} if provider is None else {"provider": provider}

    result = dispatcher.dispatch("userio.accounts.add", arguments, principal=principal)

    assert result["ok"] is True, result
    assert result["status"] == "awaiting_user"
    link = urlsplit(result["login_url"])
    assert (link.scheme, link.netloc, link.path) == ("https", "msg.bezrabotnyi.com", "/login")
    assert parse_qs(link.query) == {"next": [path]}
    assert result["connect_url"] == "https://msg.bezrabotnyi.com" + path
    assert result["userio_username"] == principal.username
    assert result == dispatcher.dispatch("userio.accounts.add", arguments, principal=principal)
    assert store.accounts() == before
    assert "credential_ref" not in json.dumps(result)
    if provider == "telegram":
        assert "QR" in result["instructions"]
        assert "обновляется" in result["instructions"]


def test_add_is_discoverable_in_both_catalogs_and_returns_mcp_content(setup):
    store, service = setup
    surface = UserIOMcpSurface(store, service, principal=replace(store.owner(), service_account=False))
    descriptions = []
    for specs in (TOOL_SPECS, MODULAR_SPECS):
        found = [spec.as_dict() for spec in specs if spec.name == "userio.accounts.add"]
        assert len(found) == 1
        description = found[0]
        assert description["inputSchema"]["additionalProperties"] is False
        assert description["inputSchema"]["required"] == []
        assert "telegram" in description["inputSchema"]["properties"]["provider"]["enum"]
        assert description["annotations"]["destructiveHint"] is False
        assert description["annotations"]["idempotentHint"] is True
        descriptions.append(description)
    assert descriptions[0] == descriptions[1]
    result = json_rpc_response(surface, {
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "userio.accounts.add", "arguments": {"provider": "telegram"}},
    })["result"]
    assert result["isError"] is False
    assert result["structuredContent"]["status"] == "awaiting_user"
    assert result["structuredContent"]["login_url"] in result["content"][0]["text"]


@pytest.mark.parametrize("restriction, error", [
    ({"read_only": True}, "read_only_token"),
    ({"meeting_recorder": True}, "meeting_recording_scope_only"),
    ({"messenger_accounts": ("telegram:12345",)}, "messenger_scope_only"),
])
@pytest.mark.parametrize("dispatcher_type", [UserIOMcpSurface, UserIOToolDispatcher])
def test_add_respects_existing_token_scope(setup, restriction, error, dispatcher_type):
    store, service = setup
    principal = replace(store.owner(), **dict(service_account=False) | restriction)
    surface = UserIOMcpSurface(store, service)
    assert "userio.accounts.add" not in {t["name"] for t in surface.tool_manifest(principal=principal)["tools"]}
    assert dispatcher_type(store, service).dispatch("userio.accounts.add", {}, principal=principal) == {
        "ok": False, "error": error}


@pytest.mark.parametrize("arguments", [
    {"provider": "https://untrusted.invalid"},
    {"provider": {"telegram": True}},
    {"provider": ""},
    {"provider": None},
    {"provider": "telegram", "password": "do-not-accept"},
])
@pytest.mark.parametrize("dispatcher_type", [UserIOMcpSurface, UserIOToolDispatcher])
def test_add_rejects_bad_provider_and_secrets(setup, arguments, dispatcher_type):
    store, service = setup
    result = dispatcher_type(store, service).dispatch("userio.accounts.add", arguments, principal=replace(store.owner(), service_account=False))
    assert result["ok"] is False
    assert result["error"] in {"unsupported_provider", "unexpected_account_add_arguments"}
    assert "do-not-accept" not in json.dumps(result)


def test_returned_link_preserves_provider_through_real_web_login(setup):
    store, service = setup
    personal, _ = store.create_user("onboarding-test", "fixture-password-123")
    surface = UserIOMcpSurface(store, service, principal=personal)
    result = surface.dispatch("userio.accounts.add", {"provider": "matrix"})
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="fixture-service"))
    thread = threading.Thread(target=server.serve_forever)
    thread.start()
    base = "http://127.0.0.1:" + str(server.server_port)
    browser = build_opener(HTTPCookieProcessor(CookieJar()))
    try:
        link = urlsplit(result["login_url"])
        login_path = link.path + "?" + link.query
        with browser.open(base + login_path, timeout=5) as response:
            html = response.read().decode()
            assert response.status == 200 and 'name="next"' in html
        target = parse_qs(link.query)["next"][0]
        body = urlencode({"username": "onboarding-test", "password": "fixture-password-123",
                          "next": target}).encode()
        with browser.open(Request(base + "/auth/session", data=body), timeout=5) as response:
            assert response.geturl() == base + target
            assert "<title>Аккаунты · UserIO</title>" in response.read().decode()
        with browser.open(base + login_path, timeout=5) as response:
            assert response.geturl() == base + target
    finally:
        server.shutdown()
        thread.join()
        server.server_close()


@pytest.mark.parametrize("dispatcher_type", [UserIOMcpSurface, UserIOToolDispatcher])
def test_add_requires_account_read_capability(setup, monkeypatch, dispatcher_type):
    store, service = setup
    monkeypatch.setattr(store, "capability_enabled", lambda capability, **kwargs: capability != "read")
    personal = replace(store.owner(), service_account=False)
    assert "userio.accounts.add" not in {t["name"] for t in UserIOMcpSurface(store, service).tool_manifest(principal=personal)["tools"]}
    assert dispatcher_type(store, service).dispatch("userio.accounts.add", {}, principal=personal) == {
        "ok": False, "error": "read_capability_disabled"}


@pytest.mark.parametrize("dispatcher_type", [UserIOMcpSurface, UserIOToolDispatcher])
def test_service_principal_can_return_public_link_without_account_management(setup, dispatcher_type):
    store, service = setup
    principal = store.owner()
    assert principal.service_account is True
    before = store.accounts()
    manifest = UserIOMcpSurface(store, service).tool_manifest(principal=principal)
    assert "userio.accounts.add" in {item["name"] for item in manifest["tools"]}
    result = dispatcher_type(store, service).dispatch(
        "userio.accounts.add", {"provider": "telegram"}, principal=principal)
    assert result["ok"] is True and result["status"] == "awaiting_user"
    assert result["login_url"] == "https://msg.bezrabotnyi.com/login?next=%2Ftelegram-qr%2F"
    assert store.accounts() == before
