from __future__ import annotations

import json
import sqlite3
import threading
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import HTTPRedirectHandler, Request, build_opener, urlopen

import pytest

from account_bindings import enroll
from universal_userio.adapters import (
    AdapterNotSupported,
    ChatGPTCDPChannelAdapter,
    MailChannelAdapter,
    TelegramChannelAdapter,
    VKChannelAdapter,
    WhatsAppChannelAdapter,
)
from universal_userio.contracts import InboxMessage
from universal_userio.http_api import handler
from universal_userio.mcp_surface import UserIOMcpSurface
from universal_userio.runtime import seed_owner_from_file
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class Generator:
    def suggest(self, **_kwargs):
        return "AI draft"


class Outbox:
    def __init__(self):
        self.calls = []

    def send_reply(self, **kwargs):
        self.calls.append(kwargs)
        return "receipt"


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *_args):
        return None


def test_users_with_same_provider_ids_are_isolated_and_approval_is_scoped(tmp_path) -> None:
    store, outbox = SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Outbox()
    service = UserIOService(store, Generator(), outbox)
    user_a, _ = store.create_user("alice", "alice-password")
    user_b, _ = store.create_user("bob", "bob-password")
    with pytest.raises(ValueError, match="route is not assigned to user"):
        service.receive(
            InboxMessage("telegram", "blocked", "chat", "blocked", 0.0),
            route_id="owner-route", user_id=user_a.user_id,
        )
    store.bind_channel_route(user_id=user_a.user_id, source="telegram", route_id="telegram")
    store.bind_channel_route(user_id=user_b.user_id, source="telegram", route_id="telegram")
    for user in (user_a, user_b):
        store.register_account(account_id='telegram:fixture', provider='telegram', display_name='fixture',
                               can_read=True, can_reply=True, credential_ref='fixture', user_id=user.user_id)

    chat_a, accepted_a = service.receive(
        InboxMessage("telegram", "same-id", "same-chat", "Alice text", 1.0),
        route_id="telegram", user_id=user_a.user_id, account_ref='telegram:fixture',
    )
    chat_b, accepted_b = service.receive(
        InboxMessage("telegram", "same-id", "same-chat", "Bob text", 1.0),
        route_id="telegram", user_id=user_b.user_id, account_ref='telegram:fixture',
    )
    surface = UserIOMcpSurface(store, service)

    assert accepted_a is accepted_b is True
    assert chat_a != chat_b
    assert surface.dispatch("userio.channels.list", {}, principal=user_a)["chats"][0]["last_message_snippet"] == "Alice text"
    assert surface.dispatch("userio.channels.read", {"chat_id": chat_b}, principal=user_a) == {
        "ok": False, "error": "field chat_id: expected an accessible ID from userio.channels.list",
        "code": "chat_not_found",
    }

    prepared = surface.dispatch(
        "userio.messages.prepare", {"conversation_id": chat_a, "text": "answer", "request_id": "multi-user-fixture-request"}, principal=user_a
    )
    assert prepared['ok'], prepared
    draft = prepared["draft_id"]
    snapshot = {"expected_text": "answer", "expected_chat_id": chat_a,
                "expected_attachments": []}
    denied = surface.dispatch(
        "userio.messages.send", {"draft_id": draft, "confirm": True, **snapshot},
        principal=user_b
    )
    sent = surface.dispatch(
        "userio.messages.send", {"draft_id": draft, "confirm": True, **snapshot},
        principal=user_a
    )

    assert denied == {
        "ok": False, "error": "field draft_id: expected an accessible ID returned when preparing a draft",
    }
    assert sent["sent"]
    assert len(outbox.calls) == 1


@pytest.mark.parametrize(
    ("adapter_type", "source"),
    [
        (TelegramChannelAdapter, "telegram"),
        (WhatsAppChannelAdapter, "whatsapp"),
        (VKChannelAdapter, "vk"),
    ],
)
def test_each_provider_wrapper_implements_unified_contract(adapter_type, source, tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / f"{source}.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    store.register_account(account_id=f'{source}:fixture', provider=source, display_name='fixture',
                           can_read=True, can_reply=True, credential_ref='fixture')
    chat_id, _ = service.receive(
        InboxMessage(source, "1", "chat", "hello", 1.0), route_id=source, account_ref=f'{source}:fixture'
    )
    adapter = adapter_type(store, service, store.default_user_id)

    assert adapter.list()[0]["id"] == chat_id
    assert adapter.read(chat_id=chat_id)["chat"]["messages"][0]["body"] == "hello"
    draft = UserIOMcpSurface(store, service).dispatch("userio.messages.prepare", {
        "conversation_id": chat_id, "text": "reply", "request_id": "provider-fixture-request"})
    assert draft["ok"], draft
    assert store.draft(draft["draft_id"]).status == "proposed"
    # Telegram/WhatsApp bridge out to the live QR connector at
    # 127.0.0.1:18095/30100; with no bridge URL set in the test env, the
    # adapter raises AdapterNotSupported with a clear reason. VK never
    # had download wired in this codebase; both still raise the same
    # public exception class so the chat-list UI can render an honest
    # "not available" modal.
    with pytest.raises(AdapterNotSupported):
        adapter.download(file_ref="missing")


def test_mail_channel_adapter_downloads_through_injected_channel(tmp_path) -> None:
    """MailChannelAdapter now routes download() through a real email channel.
    The factory hook lets tests inject a fake channel without touching IMAP."""
    from universal_userio.adapters import MailChannelAdapter
    from universal_userio.channels.core import ChatRef, DownloadedMedia, MessageRef

    class FakeChannel:
        last_call = None

        async def download_media(self, *, chat: ChatRef, message: MessageRef) -> DownloadedMedia:
            type(self).last_call = (chat, message)
            return DownloadedMedia(
                chat_id=chat, message_id=int(message),
                data=b"%PDF-1.4 fake", mime_type="application/pdf", filename="invoice.pdf",
            )

    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    cid, _ = service.receive(
        InboxMessage("gmail", "1042", "billing@example.com", "[Gmail document]", 1.0),
        route_id="gmail",
    )
    fake = FakeChannel()
    adapter = MailChannelAdapter(store, service, store.default_user_id, channel_factory=lambda: fake)
    file = adapter.download(file_ref="1042")
    assert file.filename == "invoice.pdf"
    assert file.content_type == "application/pdf"
    assert file.data.startswith(b"%PDF-1.4")
    assert FakeChannel.last_call == ("billing@example.com", 1042)


def test_telegram_channel_adapter_downloads_through_bridge(tmp_path, monkeypatch) -> None:
    """TelegramChannelAdapter POSTs {chat, chat_id, message_id} to the bridge
    and turns the bytes it gets back into a ChannelFile. The runner is
    injectable so the test never touches the live connector."""
    import urllib.request as urllib_request
    from universal_userio.adapters import TelegramChannelAdapter

    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    account_ref = "telegram:540308572"
    message_id = f"{account_ref}|-1003724214344:264"
    service.receive(
        InboxMessage("telegram", message_id, "@alice", "[Telegram document]", 1.0,
                     peer_id="-1003724214344", conversation_kind="group"),
        route_id="telegram-reply", account_ref=account_ref,
    )
    store.upsert_attachment(
        source="telegram", message_id=message_id, user_id=store.default_user_id,
        attachment={"kind": "document", "idx": 0, "filename": "from-tg.jpg",
                    "content_type": "image/jpeg"},
    )
    raw_message_id = message_id.removeprefix("telegram:")
    service.receive(
        InboxMessage("telegram", raw_message_id, "@alice", "[Legacy Telegram document]", 2.0),
        route_id="telegram-reply",
    )
    store.upsert_attachment(
        source="telegram", message_id=raw_message_id, user_id=store.default_user_id,
        attachment={"kind": "document", "idx": 0, "filename": "legacy-collision.jpg",
                    "content_type": "image/jpeg"},
    )

    captured: list[dict[str, object]] = []

    class FakeResponse:
        def __init__(self) -> None:
            self.body = b"telegram-bytes"
            self._headers = {
                "Content-Type": "image/jpeg",
                "X-Filename": "__________ _ 3.xlsx",
                "Content-Disposition": "attachment; filename=\"__________ _ 3.xlsx\"; filename*=UTF-8''%D0%9F%D1%80%D0%B8%D0%BB%D0%BE%D0%B6%D0%B5%D0%BD%D0%B8%D0%B5%20%E2%84%96%203.xlsx",
            }

        def read(self, size: int = -1) -> bytes:
            return self.body if size < 0 else self.body[:size]

        def __enter__(self):
            return self

        def __exit__(self, *_args) -> None:
            return None

        @property
        def headers(self) -> dict[str, str]:
            return self._headers

    def fake_runner(request, timeout):
        # request is the urllib.request.Request object the adapter built.
        captured.append({
            "url": request.full_url,
            "method": request.method,
            "headers": dict(request.headers),
            "body": json.loads(request.data.decode()),
        })
        return FakeResponse()

    monkeypatch.setenv("USERIO_API_TOKEN", "test-token")
    monkeypatch.setenv("USERIO_TELEGRAM_QR_URL", "http://127.0.0.1:18095")
    # Bypass __init__'s auto-fetch of os.environ; we already set the value above
    # but the adapter captured it at __init__ time which happened before
    # monkeypatch.setenv — so we pass it explicitly.
    adapter = TelegramChannelAdapter(
        store, service, store.default_user_id,
        bridge_url="http://127.0.0.1:18095",
        runner=fake_runner,
    )
    # The MCP channels.download route strips its channel prefix before calling
    # download_for_ai; the adapter must still resolve the account-scoped row.
    file = adapter.download_for_ai(file_ref=message_id.removeprefix("telegram:"),
                                   max_bytes=4 * 1024 * 1024)
    assert len(captured) == 1
    request = captured[0]
    assert request["url"].endswith("/download"), captured
    assert request["method"] == "POST"
    assert request["body"] == {
        "chat": "@alice", "chat_id": "@alice", "message_id": message_id,
        "max_bytes": 4 * 1024 * 1024,
    }
    assert request["headers"]["Authorization"] == "Bearer test-token"
    assert file.content_type == "image/jpeg"
    assert file.filename == "Приложение № 3.xlsx"
    assert file.data == b"telegram-bytes"


def test_whatsapp_channel_adapter_downloads_through_bridge(tmp_path, monkeypatch) -> None:
    """WhatsApp bridge contract mirrors Telegram: POST /download with the
    same JSON body and bearer auth."""
    from universal_userio.adapters import WhatsAppChannelAdapter

    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    service.receive(
        InboxMessage("whatsapp", "9911@s.whatsapp.net", "97103332444@s.whatsapp.net",
                     "[WhatsApp document]", 1.0),
        route_id="whatsapp-reply",
    )

    captured: dict[str, object] = {}

    class FakeResponse:
        def __init__(self) -> None:
            self.body = b"wa-bytes"
            self._headers = {"Content-Type": "application/pdf"}

        def read(self) -> bytes:
            return self.body

        def __enter__(self):
            return self

        def __exit__(self, *_args) -> None:
            return None

        @property
        def headers(self) -> dict[str, str]:
            return self._headers

    def fake_runner(request, timeout):
        captured["body"] = json.loads(request.data.decode())
        captured["url"] = request.full_url
        return FakeResponse()

    monkeypatch.setenv("USERIO_API_TOKEN", "test-token")
    monkeypatch.setenv("USERIO_WHATSAPP_BRIDGE_URL", "http://127.0.0.1:30100")
    adapter = WhatsAppChannelAdapter(
        store, service, store.default_user_id,
        bridge_url="http://127.0.0.1:30100",
        runner=fake_runner,
    )
    file = adapter.download(file_ref="9911@s.whatsapp.net")
    assert captured["body"]["chat"] == "97103332444@s.whatsapp.net"
    assert captured["body"]["message_id"] == "9911@s.whatsapp.net"
    assert captured["url"].endswith("/download")
    assert file.content_type == "application/pdf"
    assert file.data == b"wa-bytes"


def test_vk_and_sms_adapters_explain_their_unavailability(tmp_path) -> None:
    """VK flows through the browser extension; SMS carries no media at all.
    Both must raise AdapterNotSupported with a reason that an operator can
    act on, not a generic stub message."""
    from universal_userio.adapters import VKChannelAdapter, AndroidSmsChannelAdapter

    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    vk = VKChannelAdapter(store, service, store.default_user_id)
    sms = AndroidSmsChannelAdapter(store, service, store.default_user_id)
    with pytest.raises(AdapterNotSupported, match="browser extension"):
        vk.download(file_ref="x")
    with pytest.raises(AdapterNotSupported, match="deliver attachments"):
        sms.download(file_ref="x")


def test_chatgpt_cdp_adapter_reads_page_visible_chats_without_provider_credentials(tmp_path) -> None:
    class CdpMcp:
        def call(self, name, arguments):
            assert name == "list_chats" or arguments["chatRef"] == "chat_ref_1"
            if name == "list_chats":
                return {"chats": [{"chatRef": "chat_ref_1", "title": "Roadmap", "updatedAt": "2026-08-30T12:00:00Z", "unread": True}]}
            assert name == "export_chat"
            return {"content": json.dumps({"chatRef": "chat_ref_1", "title": "Roadmap", "messages": [{"messageRef": "msg_ref_1", "role": "user", "text": "status?"}]})}

    store = SQLiteUserIOStore(tmp_path / "chatgpt.sqlite3")
    enroll(store, "chatgpt", "chatgpt")
    adapter = ChatGPTCDPChannelAdapter(store, UserIOService(store, Generator(), Outbox()), store.default_user_id, client=CdpMcp())

    assert adapter.list() == [{"id": "chat_ref_1", "channel": "chatgpt", "title": "Roadmap", "last_message_snippet": "", "unread": True}]
    assert adapter.read(chat_id="chat_ref_1")["chat"]["messages"][0]["text"] == "status?"
    draft = adapter.send(chat_id="chat_ref_1", text="reply")

    class ChatGPTOutbox:
        def __init__(self):
            self.calls = []

        def send_reply(self, **_kwargs):
            raise AssertionError("ChatGPT must not use the NoticePlace route")

        def send_chatgpt_reply(self, **kwargs):
            self.calls.append(kwargs)
            return "message_ref_sent"

    outbox = ChatGPTOutbox()
    service = UserIOService(store, Generator(), outbox)
    approved = service.approve(draft.id)

    assert approved.status == "approved"
    assert outbox.calls == [{"chat_ref": "chat_ref_1", "draft_id": draft.id, "body": "reply"}]


def test_private_seed_creates_owner_login_without_exposing_password(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    seed = tmp_path / ".env.owner-seed"
    seed.write_text(
        "USERIO_SEED_USERNAME=seed-owner\nUSERIO_SEED_PASSWORD=seed-password\n",
        encoding="utf-8",
    )

    assert seed_owner_from_file(store, seed) is True
    principal, token = store.login("seed-owner", "seed-password") or (None, None)

    assert principal is not None and principal.role == "owner"
    assert store.authenticate_token(token).user_id == principal.user_id
    assert "seed-password" not in repr(principal)


def test_legacy_conversation_keeps_receiving_after_user_scoped_migration(tmp_path) -> None:
    path = tmp_path / "legacy.sqlite3"
    connection = sqlite3.connect(path)
    connection.executescript(
        """
        CREATE TABLE conversations (
            id TEXT PRIMARY KEY,conversation_key TEXT UNIQUE NOT NULL,route_id TEXT NOT NULL,
            source TEXT NOT NULL,sender TEXT NOT NULL,identity_id TEXT,
            response_mode TEXT NOT NULL,updated_at REAL NOT NULL
        );
        CREATE TABLE messages (
            source TEXT NOT NULL,message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
            sender TEXT NOT NULL,body TEXT NOT NULL,received_at REAL NOT NULL,seen_at REAL,
            PRIMARY KEY(source,message_id)
        );
        CREATE TABLE drafts (
            id TEXT PRIMARY KEY,conversation_id TEXT NOT NULL,body TEXT NOT NULL,status TEXT NOT NULL,
            created_at REAL NOT NULL,approved_at REAL,outbox_receipt TEXT
        );
        CREATE TABLE identities (
            source TEXT NOT NULL,external_id TEXT NOT NULL,identity_id TEXT NOT NULL,
            display_name TEXT NOT NULL,PRIMARY KEY(source,external_id)
        );
        CREATE TABLE reply_rules (
            identity_id TEXT NOT NULL,source TEXT NOT NULL,route_id TEXT NOT NULL,
            response_mode TEXT NOT NULL,PRIMARY KEY(identity_id,source)
        );
        CREATE TABLE provider_accounts (
            id TEXT PRIMARY KEY,provider TEXT NOT NULL,display_name TEXT NOT NULL,
            can_read INTEGER NOT NULL,can_reply INTEGER NOT NULL,credential_ref TEXT NOT NULL,
            enabled INTEGER NOT NULL
        );
        INSERT INTO conversations VALUES
            ('legacy-chat','telegram:chat','telegram','telegram','chat','person','auto_send',1);
        INSERT INTO messages VALUES
            ('telegram','1','legacy-chat','chat','old',1,1);
        """
    )
    connection.close()
    store = SQLiteUserIOStore(path)
    service = UserIOService(store, Generator(), Outbox())

    chat_id, accepted = service.receive(
        InboxMessage("telegram", "2", "chat", "new", 2.0), route_id="telegram"
    )

    assert accepted is True
    assert chat_id == "legacy-chat"
    record = store.conversation(chat_id)
    assert [message["body"] for message in record["messages"]] == ["old", "new"]
    assert record["identity_id"] == "person"
    assert record["response_mode"] == "auto_send"
    assert record["messages"][0]["seen_at"] == 1


def test_ambiguous_or_unknown_explicit_connector_account_fails_closed(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    first, _ = store.create_user("first-user", "first-password")
    second, _ = store.create_user("second-user", "second-password")
    for user in (first, second):
        store.register_account(
            account_id="shared", provider="telegram", display_name="Shared",
            can_read=True, can_reply=True, credential_ref=f"connector:{user.user_id}",
            user_id=user.user_id,
        )

    with pytest.raises(ValueError, match="ambiguous"):
        store.ingress_user(source="telegram", account_id="shared")
    with pytest.raises(ValueError, match="not registered"):
        store.ingress_user(source="telegram", account_id="missing")


def test_http_user_creation_login_and_sse_mcp(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="service-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    try:
        create = Request(
            base + "/v1/users", data=b'{"username":"connector","password":"connector-password"}',
            method="POST", headers={
                "Authorization": "Bearer service-token", "Content-Type": "application/json",
            },
        )
        with urlopen(create) as response:
            created = json.loads(response.read())
        login = Request(
            base + "/auth/login", data=b'{"username":"connector","password":"connector-password"}',
            method="POST", headers={"Content-Type": "application/json"},
        )
        with urlopen(login) as response:
            user_token = json.loads(response.read())["token"]
        mcp = Request(
            base + "/mcp",
            data=b'{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}',
            method="POST", headers={
                "Authorization": f"Bearer {user_token}",
                "Content-Type": "application/json", "Accept": "text/event-stream",
            },
        )
        with urlopen(mcp) as response:
            body = response.read()

        assert created["token_returned_once"] is True
        assert response.headers["Content-Type"].startswith("text/event-stream")
        assert body.startswith(b"event: message\ndata: ")
        payload = json.loads(body.split(b"data: ", 1)[1])
        assert "userio.channels.list" in {tool["name"] for tool in payload["result"]["tools"]}
    finally:
        server.shutdown()
        server.server_close()


def test_dashboard_requires_login_and_uses_user_scoped_session(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    roomhacker, _ = store.create_user("roomhacker", "dashboard-password")
    other, _ = store.create_user("other-user", "other-password")
    store.register_account(
        account_id="gmail-megamen932", provider="gmail", display_name="roomhacker@gmail.com",
        can_read=True, can_reply=False, credential_ref="himalaya:gmail",
        user_id=roomhacker.user_id,
    )
    store.register_account(
        account_id="chatgpt:work", provider="chatgpt", display_name="ChatGPT Work",
        can_read=True, can_reply=False, credential_ref="chatgpt-session:work",
        user_id=roomhacker.user_id,
    )
    store.register_account(
        account_id="gmail-personal", provider="gmail", display_name="Personal Gmail",
        can_read=True, can_reply=False, credential_ref="legacy:personal",
        user_id=roomhacker.user_id,
    )
    store.register_account(
        account_id="gmail-other", provider="gmail", display_name="other@gmail.com",
        can_read=True, can_reply=False, credential_ref="himalaya:other", user_id=other.user_id,
    )
    service = UserIOService(store, Generator(), Outbox())
    store.bind_channel_route(
        user_id=roomhacker.user_id, source="mail", route_id="gmail-read-only",
    )
    service.receive(
        InboxMessage("gmail", "mail-1", "sender@example.test", "hello", 123.0),
        route_id="gmail-read-only", user_id=roomhacker.user_id,
    )
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="service-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    opener = build_opener(NoRedirect())
    try:
        with pytest.raises(HTTPError) as anonymous:
            opener.open(base + "/app")
        assert anonymous.value.code == 302
        assert anonymous.value.headers["Location"] == "/login?next=%2Fapp"

        with urlopen(base + "/login") as response:
            page = response.read().decode()
        assert 'name="username"' in page
        assert 'name="password"' in page

        with pytest.raises(HTTPError) as login:
            opener.open(Request(
                base + "/auth/session",
                data=urlencode({"username": "roomhacker", "password": "dashboard-password"}).encode(),
                headers={"Content-Type": "application/x-www-form-urlencoded"},
            ))
        assert login.value.code == 302
        assert login.value.headers["Location"] == "/"
        cookie = login.value.headers["Set-Cookie"].split(";", 1)[0]

        with urlopen(Request(base + "/v1/accounts", headers={"Cookie": cookie})) as response:
            accounts = json.loads(response.read())["accounts"]
        assert [account["display_name"] for account in accounts] == [
            "ChatGPT Work", "roomhacker@gmail.com", "Personal Gmail",
        ]
        assert accounts[0]["source"] == "chatgpt:work"
        assert accounts[1]["source"] == "gmail"
        assert accounts[1]["last_message_at"] == 123.0
        assert accounts[2]["source"] == "gmail:personal"
        assert all("credential_ref" not in account for account in accounts)
    finally:
        server.shutdown()
        server.server_close()


def test_dashboard_signup_creates_an_isolated_user_session(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    store.register_account(
        account_id="owner-mail", provider="gmail", display_name="owner@gmail.com",
        can_read=True, can_reply=False, credential_ref="himalaya:owner",
    )
    service = UserIOService(store, Generator(), Outbox())
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="service-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    opener = build_opener(NoRedirect())
    try:
        with urlopen(base + "/login") as response:
            assert b'href="/signup?' in response.read()
        with urlopen(base + "/signup") as response:
            page = response.read()
        assert b'action="/auth/signup"' in page
        assert b'name="password_confirm"' in page

        with pytest.raises(HTTPError) as signup:
            opener.open(Request(
                base + "/auth/signup",
                data=urlencode({
                    "username": "new-person", "password": "new-password",
                    "password_confirm": "new-password",
                }).encode(),
                headers={"Content-Type": "application/x-www-form-urlencoded"},
            ))
        assert signup.value.code == 302
        assert signup.value.headers["Location"] == "/"
        cookie = signup.value.headers["Set-Cookie"].split(";", 1)[0]

        with urlopen(Request(base + "/v1/accounts", headers={"Cookie": cookie})) as response:
            assert json.loads(response.read()) == {"accounts": []}
        principal = store.authenticate_credentials("new-person", "new-password")
        assert principal is not None and principal.role == "user"
    finally:
        server.shutdown()
        server.server_close()
