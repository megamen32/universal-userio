from __future__ import annotations

import json
import threading
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import pytest

from universal_userio.contracts import InboxMessage
from universal_userio.http_api import handler
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore


class Generator:
    def suggest(self, *, conversation_id: str, latest_message: InboxMessage) -> str:
        return "draft for " + latest_message.body


class Outbox:
    def __init__(self) -> None:
        self.calls = []

    def send_reply(self, **kwargs) -> str:
        self.calls.append(kwargs)
        return "event_1"


def test_context_preferences_http_are_authenticated_and_user_scoped(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    _other, other_token = store.create_user(
        "context-http-user", "correct horse battery staple",
    )
    server = ThreadingHTTPServer(
        ("127.0.0.1", 0), handler(service, token="owner-token")
    )
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"

    def request(method: str, bearer: str, payload: dict | None = None):
        data = None if payload is None else json.dumps(payload).encode()
        raw = Request(
            base + "/v1/preferences/context", data=data, method=method,
            headers={
                "Authorization": f"Bearer {bearer}",
                **({"Content-Type": "application/json"} if data else {}),
            },
        )
        try:
            with urlopen(raw) as response:
                return response.status, json.loads(response.read())
        except HTTPError as error:
            return error.code, json.loads(error.read())

    try:
        assert request("GET", "")[0] == 401
        owner_status, owner_payload = request("GET", "owner-token")
        assert owner_status == 200
        assert owner_payload["context"]["message_count"] == 3
        assert owner_payload["context"]["max_message_count"] == 150
        assert owner_payload["context"]["token_budget"] == 1000
        assert owner_payload["context"]["max_token_budget"] == 48_000
        assert owner_payload["context"]["cache_channels"]["telegram"] is True
        assert owner_payload["context"]["cache_channels"]["gmail"] is False
        assert owner_payload["context"]["models"] == {
            "text": "MiniMax-M2.7", "image": "MiniMax-M3.1-Flash",
        }
        assert request("POST", other_token, {
            "message_count": 7, "max_message_count": 80,
            "token_budget": 2400, "max_token_budget": 24_000,
            "summary_token_budget": 800, "summary_retention_days": 45,
            "cache_channels": {"telegram": True, "gmail": True},
            "cache_conversation_kinds": {"direct": True, "group": False},
        }) == (200, {"context": {
            "message_count": 7, "max_message_count": 80,
            "token_budget": 2400, "max_token_budget": 24_000,
            "summary_token_budget": 800, "summary_retention_days": 45,
            "cache_channels": {
                "telegram": True, "gmail": True, "whatsapp": False,
                "max": False, "sms": False, "chatgpt": False, "vk": False,
            },
            "cache_conversation_kinds": {
                "direct": True, "group": False, "channel": False, "unknown": False,
            },
            "models": {"text": "MiniMax-M2.7", "image": "MiniMax-M3.1-Flash"},
        }})
        assert request("GET", "owner-token")[1]["context"]["message_count"] == 3
        assert request("POST", other_token, {
            "message_count": 21, "token_budget": 2400,
        })[0] == 400
    finally:
        server.shutdown()
        server.server_close()


def test_authenticated_accounts_request_does_not_wait_for_semantic_backfill_read(tmp_path, monkeypatch) -> None:
    """A cold-history scan must not pin the shared request connection/lock."""
    import sqlite3
    from universal_userio.semantic_index import SemanticSettings, backfill_step, initialize

    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    uid = store.owner().user_id
    initialize(store)
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="owner-token"))
    server_thread = threading.Thread(target=server.serve_forever, daemon=True)
    server_thread.start()
    read_entered, release_read = threading.Event(), threading.Event()
    real_connect = sqlite3.connect

    class BlockingConnection:
        def __init__(self, connection):
            self.connection = connection

        def execute(self, sql, *args):
            if "FROM messages" in sql and "ORDER BY rowid LIMIT" in sql:
                read_entered.set()
                assert release_read.wait(5), "test did not release semantic read"
            return self.connection.execute(sql, *args)

        def __getattr__(self, name):
            return getattr(self.connection, name)

    def connect(*args, **kwargs):
        connection = real_connect(*args, **kwargs)
        return BlockingConnection(connection) if kwargs.get("uri") else connection

    monkeypatch.setattr("universal_userio.store.sqlite3.connect", connect)
    worker = threading.Thread(
        target=backfill_step, args=(store, SemanticSettings()),
        kwargs={"user_id": uid, "limit": 1}, daemon=True,
    )
    worker.start()
    try:
        assert read_entered.wait(5), "semantic history query did not start on a read-only connection"
        request = Request(
            f"http://127.0.0.1:{server.server_port}/v1/accounts",
            headers={"Authorization": "Bearer owner-token"},
        )
        with urlopen(request, timeout=1) as response:
            assert response.status == 200
            assert json.loads(response.read())["accounts"] == []
    finally:
        release_read.set()
        worker.join(5)
        server.shutdown()
        server.server_close()
    assert not worker.is_alive()


def test_v1_runtime_identity_is_bearer_protected_and_allowlisted(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    _, user_token = service._store.create_user("runtime-reader", "correct horse battery staple")
    identity = {
        "schema_version": 1,
        "commit": "a" * 40,
        "manifest_sha256": "b" * 64,
        "verified": True,
        "release_file": "/private/sentinel/path",
        "secret": "TOP-SECRET-SENTINEL",
    }
    server = ThreadingHTTPServer(
        ("127.0.0.1", 0), handler(service, token="test-token", runtime_identity=identity)
    )
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    try:
        try:
            urlopen(base + "/v1/runtime")
        except HTTPError as error:
            assert error.code == 401
        else:
            raise AssertionError("runtime identity leaked without authentication")

        expected = {
            "schema_version": 1,
            "commit": "a" * 40,
            "manifest_sha256": "b" * 64,
            "verified": True,
        }
        for bearer in ("test-token", user_token):
            request = Request(
                base + "/v1/runtime", headers={"Authorization": f"Bearer {bearer}"}
            )
            with urlopen(request) as response:
                raw = response.read()
                assert response.status == 200
            assert json.loads(raw) == expected
            assert b"private" not in raw
            assert b"TOP-SECRET-SENTINEL" not in raw
    finally:
        server.shutdown()
        server.server_close()


def test_workspace_events_http_is_authenticated_user_scoped_and_read_only(tmp_path) -> None:
    outbox = Outbox()
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), outbox)
    other, other_token = store.create_user("workspace-user", "correct horse battery staple")
    store.bind_channel_route(user_id=other.user_id, source="matrix", route_id="workspace-other")
    owner_conversation, _ = service.receive(
        InboxMessage("gmail:self", "owner-message", "self@example.test", "/work alpha item", 1.0),
        route_id="workspace-owner",
    )
    store.set_conversation_account(owner_conversation, "gmail-self")
    service.receive(
        InboxMessage("matrix", "other-message", "other", "private other", 2.0,
                     conversation_kind="direct"),
        route_id="workspace-other", user_id=other.user_id,
    )
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="owner-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"

    def get(suffix: str, bearer: str = "") -> tuple[int, dict]:
        headers = {"Authorization": f"Bearer {bearer}"} if bearer else {}
        request = Request(base + suffix, headers=headers)
        try:
            with urlopen(request) as response:
                return response.status, json.loads(response.read())
        except HTTPError as error:
            return error.code, json.loads(error.read())

    try:
        assert get("/v1/workspace/events")[0] == 401
        code, owner_page = get("/v1/workspace/events?after=0&limit=1", "owner-token")
        assert code == 200
        assert owner_page["schema"] == "universal.workspace-events.v1"
        assert [event["message_id"] for event in owner_page["events"]] == ["owner-message"]
        assert owner_page["events"][0]["account_ref"] == "gmail-self"
        assert owner_page["events"][0]["route_id"] == "workspace-owner"
        assert owner_page["cursor"] == owner_page["head"]
        assert store.new_messages()[0]["message_id"] == "owner-message"
        assert get(f"/v1/workspace/events?after={owner_page['cursor']}", "owner-token")[1]["events"] == []

        code, other_page = get("/v1/workspace/events?after=0", other_token)
        assert code == 200
        assert [event["message_id"] for event in other_page["events"]] == ["other-message"]
        for suffix in (
            "/v1/workspace/events?after=-1",
            "/v1/workspace/events?after=not-a-cursor",
            "/v1/workspace/events?limit=101",
            "/v1/workspace/events?after=0&after=1",
            f"/v1/workspace/events?user_id={other.user_id}",
        ):
            assert get(suffix, "owner-token")[0] == 400
        store.set_user_capability("read", False, user_id=other.user_id)
        assert get("/v1/workspace/events", other_token)[0] == 403
        assert outbox.calls == []
    finally:
        server.shutdown()
        server.server_close()


def test_http_business_path_requires_auth_and_only_sends_after_approval(tmp_path) -> None:
    outbox = Outbox()
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), outbox)
    service._store.register_account(account_id="telegram:1", provider="telegram",
                                   display_name="Telegram", enabled=True, can_read=True,
                                   can_reply=True, credential_ref="telegram-qr:account-1",
                                   user_id=service._store.default_user_id)
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    try:
        payload = {"route_id": "telegram-reply", "account_id": "telegram:1", "message": {"schema": "universal.inbox.message.v1", "source": "telegram", "message_id": "1", "sender": "chat", "body": "hello"}}
        request = Request(base + "/v1/messages", data=json.dumps(payload).encode(), method="POST", headers={"Content-Type": "application/json"})
        try:
            urlopen(request)
        except HTTPError as error:
            assert error.code == 401
        else:
            raise AssertionError("unauthenticated ingress was accepted")

        request.add_header("Authorization", "Bearer test-token")
        with urlopen(request) as response:
            accepted = json.loads(response.read())
        assert accepted["accepted"] is True
        assert accepted["draft"] is None
        assert outbox.calls == []

        propose = Request(base + f"/v1/conversations/{accepted['conversation_id']}/ai-drafts", data=b"{}", method="POST", headers={"Authorization": "Bearer test-token"})
        with urlopen(propose) as response:
            draft = json.loads(response.read())["drafts"][0]

        manual = Request(base + "/v1/messages/prepare", data=json.dumps({
            "conversation_id": accepted["conversation_id"], "text": "manual answer",
            "request_id": "http-manual-answer-0001"}).encode(), method="POST",
            headers={"Authorization": "Bearer test-token", "Content-Type": "application/json"})
        with urlopen(manual) as response:
            assert json.loads(response.read())["body"] == "manual answer"

        approve = Request(base + f"/v1/drafts/{draft['id']}/approve", data=b"{}", method="POST", headers={"Authorization": "Bearer test-token"})
        with urlopen(approve) as response:
            assert json.loads(response.read())["status"] == "approved"
        assert outbox.calls[0]["route_id"] == "telegram-reply"
    finally:
        server.shutdown()
        server.server_close()


def test_http_control_plane_applies_identity_rule_and_lists_new_messages(tmp_path) -> None:
    outbox = Outbox()
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), outbox)
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"

    def post(path: str, body: dict) -> dict:
        request = Request(base + path, data=json.dumps(body).encode(), method="POST", headers={"Authorization": "Bearer test-token", "Content-Type": "application/json"})
        with urlopen(request) as response:
            return json.loads(response.read())

    try:
        assert post("/v1/accounts", {"id": "vk-sales", "provider": "vk", "display_name": "Sales VK", "can_read": True, "can_reply": True, "credential_ref": "secret://userio/vk-sales"})["accepted"] is True
        accounts = Request(base + "/v1/accounts", headers={"Authorization": "Bearer test-token"})
        with urlopen(accounts) as response:
            assert json.loads(response.read())["accounts"][0]["capabilities"] == ["read", "reply"]
        assert post("/v1/identities", {"source": "vk", "external_id": "anna-vk", "identity_id": "person_anna", "display_name": "Anna"})["accepted"] is True
        assert post("/v1/reply-rules", {"identity_id": "person_anna", "source": "vk", "route_id": "vip-vk", "mode": "auto_send"})["accepted"] is True
        received = post("/v1/messages", {"route_id": "ordinary-vk", "message": {"schema": "universal.inbox.message.v1", "source": "vk", "message_id": "1", "sender": "anna-vk", "body": "help", "conversation_kind": "direct"}})

        assert received["draft"]["status"] == "approved"
        assert outbox.calls[0]["route_id"] == "vip-vk"
        inbox = Request(base + "/v1/inbox", headers={"Authorization": "Bearer test-token"})
        with urlopen(inbox) as response:
            assert json.loads(response.read())["messages"][0]["identity_id"] == "person_anna"
        conversations = Request(base + "/v1/conversations?source=vk", headers={"Authorization": "Bearer test-token"})
        with urlopen(conversations) as response:
            assert json.loads(response.read())["conversations"][0]["unread_count"] == 1
    finally:
        server.shutdown()
        server.server_close()


def test_conversations_preview_falls_back_to_last_text_when_latest_is_attachment(tmp_path) -> None:
    """When the latest message is an attachment placeholder, the chat list and
    search results must surface the most recent real text body instead. This is
    what made "догов" miss `+79103332444` in the Marat review."""
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    route_id = "tg-reply"
    cid, _ = service.receive(
        InboxMessage("telegram", "1", "client", "И приложите договор пожалуйста", 100.0),
        route_id=route_id,
    )
    service.receive(
        InboxMessage("telegram", "2", "client", "[Telegram document]", 200.0),
        route_id=route_id,
    )
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    try:
        request = Request(base + "/v1/conversations", headers={"Authorization": "Bearer test-token"})
        with urlopen(request) as response:
            payload = json.loads(response.read())
        conversation = payload["conversations"][0]
        assert conversation["preview"] == "И приложите договор пожалуйста", (
            f"placeholder leaked into preview: {conversation['preview']!r}"
        )
    finally:
        server.shutdown()
        server.server_close()


def test_conversations_list_bounds_preview_without_truncating_stored_message(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    body = "x" * 10_000
    conversation_id, _ = service.receive(
        InboxMessage("gmail", "large-1", "sender@example.test", body, 100.0),
        route_id="gmail-read-only",
    )
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    try:
        request = Request(base + "/v1/conversations?source=gmail", headers={"Authorization": "Bearer test-token"})
        with urlopen(request) as response:
            conversation = json.loads(response.read())["conversations"][0]
        assert len(conversation["preview"]) == 4096
        assert service._store.conversation(conversation_id)["messages"][0]["body"] == body
    finally:
        server.shutdown()
        server.server_close()


def test_exact_gmail_source_keeps_selected_account_separate_from_platform_view(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    service.receive(InboxMessage("gmail", "main-1", "a@example.test", "main", 100.0), route_id="gmail-read-only")
    service.receive(InboxMessage("gmail:other", "other-1", "b@example.test", "other", 200.0), route_id="gmail-read-only")
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    headers = {"Authorization": "Bearer test-token"}
    try:
        with urlopen(Request(base + "/v1/conversations?source=gmail", headers=headers)) as response:
            grouped = json.loads(response.read())["conversations"]
        with urlopen(Request(base + "/v1/conversations?source=gmail&exact_source=1", headers=headers)) as response:
            exact = json.loads(response.read())["conversations"]
        assert {item["source"] for item in grouped} == {"gmail", "gmail:other"}
        assert {item["source"] for item in exact} == {"gmail"}
    finally:
        server.shutdown()
        server.server_close()


def test_conversations_are_sorted_by_latest_message_not_conversation_updated_at(tmp_path) -> None:
    """An older conversation that just received a fresh message must rank above
    a conversation that was merely re-tagged without new activity."""
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    fresh, _ = service.receive(
        InboxMessage("telegram", "fresh", "x", "свежее сообщение", 1000.0), route_id="tg-reply",
    )
    stale, _ = service.receive(
        InboxMessage("telegram", "stale", "y", "старое сообщение", 100.0), route_id="tg-reply",
    )
    # Add a draft on the older conversation so its updated_at jumps ahead of
    # the newer conversation in the legacy sort; the new contract must still
    # rank by last_at and keep `fresh` first.
    from universal_userio.contracts import ReplyDraft
    service._store.add_draft(
        ReplyDraft(id="draft-touch", conversation_id=stale, body="touch", status="proposed"),
    )
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    try:
        request = Request(base + "/v1/conversations", headers={"Authorization": "Bearer test-token"})
        with urlopen(request) as response:
            payload = json.loads(response.read())
        assert [c["id"] for c in payload["conversations"]] == [fresh, stale], payload
    finally:
        server.shutdown()
        server.server_close()


def test_conversation_list_account_activity_keeps_per_source_max_timestamp(tmp_path) -> None:
    """Account switching must keep native unread counts, source filters and account recency."""
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    service.receive(InboxMessage("telegram", "tg-1", "Alice", "first", 20.0),
                    route_id="tg-reply")
    service.receive(InboxMessage("telegram", "tg-2", "Bob", "second", 50.0),
                    route_id="tg-reply")
    service.receive(InboxMessage("telegram", "tg-3", "Alice", "latest", 80.0),
                    route_id="tg-reply")
    service.receive(InboxMessage("gmail", "mail-1", "Client", "email", 120.0),
                    route_id="mail")
    service.receive(InboxMessage("gmail:secondary", "mail-2", "Other", "other mail", 150.0),
                    route_id="mail")

    telegram = store.conversations(source="telegram")
    assert len(telegram) == 2
    assert all("peer_id" in row for row in telegram)
    assert all(row["account_last_at"] == 80.0 for row in telegram)
    assert [row["last_at"] for row in telegram] == [80.0, 50.0]
    assert [row["unread_count"] for row in telegram] == [2, 1]

    gmail = store.conversations(source="gmail")
    assert {row["source"] for row in gmail} == {"gmail", "gmail:secondary"}
    assert {row["source"]: row["account_last_at"] for row in gmail} == {
        "gmail": 120.0, "gmail:secondary": 150.0,
    }
    assert [row["source"] for row in store.conversations(
        source="gmail", exact_source=True)] == ["gmail"]
    assert len(store.conversations()) == 4
    store.close()


def test_conversation_media_endpoint_describes_attachment_placeholder(tmp_path) -> None:
    """The /media endpoint pins the contract for attachment bubbles: every
    adapter currently reports `available=false` because StoredChannelAdapter
    does not implement download. The frontend relies on this contract to
    render an honest "not yet wired" modal instead of a silently dead click."""
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    cid, _ = service.receive(
        InboxMessage("telegram", "doc-1", "client", "[Telegram document]", 1.0), route_id="tg-reply",
    )
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    try:
        request = Request(
            base + f"/v1/conversations/{cid}/media/doc-1",
            headers={"Authorization": "Bearer test-token"},
        )
        with urlopen(request) as response:
            payload = json.loads(response.read())
        assert payload["kind"] == "document", payload
        assert payload["available"] is False
        assert payload["reason"], "expected a non-empty reason when media is unavailable"
    finally:
        server.shutdown()
        server.server_close()



def test_transcribed_audio_media_keeps_voice_kind_after_body_promotion(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    cid, _ = service.receive(
        InboxMessage(
            "telegram", "voice-1", "client", "Распознанный текст", 1.0,
            attachments=({
                "kind": "voice", "content_type": "audio/ogg", "filename": "voice-1.ogg",
                "transcript": "Распознанный текст", "transcription_status": "completed",
                "transcription_model": "whisper-1",
            },),
        ),
        route_id="tg-reply",
    )
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        request = Request(
            f"http://127.0.0.1:{server.server_port}/v1/conversations/{cid}/media/voice-1",
            headers={"Authorization": "Bearer test-token"},
        )
        with urlopen(request) as response:
            payload = json.loads(response.read())
        assert payload["kind"] == "voice"
        assert payload["attachments"][0]["transcription_status"] == "completed"
        assert payload["attachments"][0]["transcription_model"] == "whisper-1"
    finally:
        server.shutdown()
        server.server_close()


def test_conversation_media_endpoint_rejects_unknown_message(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    cid, _ = service.receive(
        InboxMessage("telegram", "x", "client", "hi", 1.0), route_id="tg-reply",
    )
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    try:
        request = Request(
            base + f"/v1/conversations/{cid}/media/missing",
            headers={"Authorization": "Bearer test-token"},
        )
        try:
            urlopen(request)
        except HTTPError as error:
            assert error.code == 404
        else:
            raise AssertionError("expected 404 for unknown message_id")
    finally:
        server.shutdown()
        server.server_close()


def test_conversation_media_endpoint_streams_real_bytes_for_email(tmp_path) -> None:
    """With a fake email channel injected into MailChannelAdapter, the
    /media and /media/raw endpoints must surface the real filename,
    content_type and bytes — proving the contract works end to end."""
    from universal_userio.adapters import MailChannelAdapter
    from universal_userio.channels.core import ChatRef, DownloadedMedia, MessageRef

    class FakeEmail:
        async def download_media(self, *, chat: ChatRef, message: MessageRef) -> DownloadedMedia:
            return DownloadedMedia(
                chat_id=chat, message_id=int(message),
                data=b"%PDF-1.4 demo", mime_type="application/pdf", filename="invoice.pdf",
            )

    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    cid, _ = service.receive(
        InboxMessage("gmail", "1042", "billing@example.com", "[Gmail document]", 1.0),
        route_id="gmail",
    )
    service._mail_adapter_factory = lambda: FakeEmail()  # opaque injection point
    # Patch the adapter picker so the test can route through the fake.
    from universal_userio import http_api as api
    original = api._adapter_for_message
    def patched(service, message, user_id):
        adapter = MailChannelAdapter(
            service._store, service, user_id, channel_factory=service._mail_adapter_factory,
        )
        return adapter
    api._adapter_for_message = patched
    try:
        server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        base = f"http://127.0.0.1:{server.server_port}"
        try:
            meta_request = Request(
                base + f"/v1/conversations/{cid}/media/1042",
                headers={"Authorization": "Bearer test-token"},
            )
            with urlopen(meta_request) as response:
                meta = json.loads(response.read())
            assert meta["available"] is True, meta
            assert meta["filename"] == "invoice.pdf"
            assert meta["content_type"] == "application/pdf"
            assert meta["size"] == len(b"%PDF-1.4 demo")
            assert meta["download_url"].endswith("/raw")

            raw_request = Request(
                base + f"/v1/conversations/{cid}/media/1042/raw",
                headers={"Authorization": "Bearer test-token"},
            )
            with urlopen(raw_request) as response:
                body = response.read()
                content_type = response.headers.get("Content-Type")
                disposition = response.headers.get("Content-Disposition")
            assert body == b"%PDF-1.4 demo"
            assert content_type == "application/pdf"
            assert "invoice.pdf" in (disposition or "")
        finally:
            server.shutdown()
            server.server_close()
    finally:
        api._adapter_for_message = original


def test_email_messages_share_one_case_insensitive_conversation(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    first = InboxMessage("email", "1", "Anna@Example.com", "first", 1.0)
    second = InboxMessage("gmail", "2", "anna@example.com", "second", 2.0)
    first_id, _ = service.receive(first, route_id="email-reply")
    second_id, _ = service.receive(second, route_id="email-reply")
    assert first_id == second_id


def test_gmail_account_lane_is_accepted_and_groups_by_sender(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    first = InboxMessage("gmail", "1", "Anna@Example.com", "first", 1.0)
    second = InboxMessage("gmail:careviolan", "2", "anna@example.com", "second", 2.0)
    first_id, _ = service.receive(first, route_id="gmail-read-only")
    second_id, _ = service.receive(second, route_id="gmail-read-only")
    assert first_id == second_id


def test_public_landing_has_visible_cabinet_and_message_data_remains_protected(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        with urlopen(f"http://127.0.0.1:{server.server_port}/") as response:
            page = response.read()
            assert response.geturl().endswith("/")
        assert b"UserIO" in page or b"User.io" in page
        assert 'Личный кабинет'.encode() in page and b'href="/login"' in page
        assert b'name="password"' not in page
        try:
            urlopen(f"http://127.0.0.1:{server.server_port}/v1/inbox")
        except HTTPError as error:
            assert error.code == 401
        else:
            raise AssertionError("dashboard API data leaked without token")
    finally:
        server.shutdown()
        server.server_close()


def test_http_mcp_surface_is_bearer_protected_and_advertises_userio_tools(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        request = Request(f"http://127.0.0.1:{server.server_port}/mcp", data=b'{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}', method="POST", headers={"Authorization": "Bearer test-token", "Content-Type": "application/json"})
        with urlopen(request) as response:
            result = json.loads(response.read())["result"]
        names = [tool["name"] for tool in result["tools"]]
        assert "userio.messages.prepare" in names
        assert "userio.messages.send" in names
    finally:
        server.shutdown()
        server.server_close()


def test_http_mcp_latest_protocol_uses_per_request_version_and_header(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "mcp-latest-http.sqlite3"), Generator(), Outbox())
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    url = f"http://127.0.0.1:{server.server_port}/mcp"
    body = json.dumps({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "userio.channels.list", "arguments": {"channel": "telegram"},
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "1"},
            },
        },
    }).encode()
    headers = {
        "Authorization": "Bearer test-token", "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream", "Mcp-Method": "tools/call",
        "Mcp-Name": "userio.channels.list",
        "Origin": url.rsplit("/mcp", 1)[0],
    }
    try:
        valid = Request(url, data=body, method="POST", headers={**headers, "MCP-Protocol-Version": "2026-07-28"})
        with urlopen(valid) as response:
            raw = response.read().decode()
            payload = json.loads(raw.split("data: ", 1)[1].split("\n", 1)[0]) if raw.startswith("event:") else json.loads(raw)
            result = payload["result"]
        assert result["resultType"] == "complete"
        assert result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"] == "universal-userio"

        missing = Request(url, data=body, method="POST", headers=headers)
        try:
            urlopen(missing)
        except HTTPError as error:
            assert error.code == 400
            assert "MCP-Protocol-Version" in json.loads(error.read())["error"]["message"]
        else:
            raise AssertionError("modern MCP request without version header was accepted")

        mismatch = Request(url, data=body, method="POST", headers={**headers, "MCP-Protocol-Version": "2025-11-25"})
        try:
            urlopen(mismatch)
        except HTTPError as error:
            assert error.code == 400
            assert json.loads(error.read())["error"]["code"] == -32020
        else:
            raise AssertionError("mismatched MCP protocol header was accepted")

        wrong_name = Request(
            url, data=body, method="POST",
            headers={**headers, "MCP-Protocol-Version": "2026-07-28", "Mcp-Name": "other.tool"},
        )
        try:
            urlopen(wrong_name)
        except HTTPError as error:
            assert error.code == 400
            assert json.loads(error.read())["error"]["code"] == -32020
        else:
            raise AssertionError("mismatched MCP name header was accepted")

        foreign_origin = Request(
            url, data=body, method="POST",
            headers={**headers, "MCP-Protocol-Version": "2026-07-28", "Origin": "https://attacker.example"},
        )
        try:
            urlopen(foreign_origin)
        except HTTPError as error:
            assert error.code == 403
        else:
            raise AssertionError("foreign Origin was accepted by MCP endpoint")

        malformed_origin = Request(
            url, data=body, method="POST",
            headers={**headers, "MCP-Protocol-Version": "2026-07-28", "Origin": "https://[invalid"},
        )
        try:
            urlopen(malformed_origin)
        except HTTPError as error:
            assert error.code == 403
        else:
            raise AssertionError("malformed Origin was accepted by MCP endpoint")
    finally:
        server.shutdown()
        server.server_close()


def test_http_mcp_modern_version_header_fills_omitted_empty_client_metadata(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "mcp-header-compat.sqlite3"), Generator(), Outbox())
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        body = json.dumps({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "userio.channels.list", "arguments": {"channel": "telegram"}},
        }).encode()
        request = Request(
            f"http://127.0.0.1:{server.server_port}/mcp", data=body, method="POST",
            headers={
                "Authorization": "Bearer test-token", "Content-Type": "application/json",
                "MCP-Protocol-Version": "2026-07-28", "Mcp-Method": "tools/call",
                "Mcp-Name": "userio.channels.list",
            },
        )
        with urlopen(request) as response:
            payload = json.loads(response.read())
        assert payload["result"]["resultType"] == "complete"
        assert payload["result"]["structuredContent"]["ok"] is True
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=2)


def test_http_mcp_legacy_client_header_is_not_treated_as_modern(tmp_path) -> None:
    """A 2025-era SDK must be served on the legacy path, not rejected.

    The MCP spec of that era requires every HTTP client to send
    `MCP-Protocol-Version`, so the header alone cannot mean "modern client".
    Treating it as such pushed MiniMax Code and other 2025-era clients into
    the 2026-07-28 branch and failed them with -32020 for missing per-request
    metadata. Such a client must get the legacy handshake (2024-11-05) and
    working tools.
    """
    service = UserIOService(SQLiteUserIOStore(tmp_path / "mcp-legacy-http.sqlite3"), Generator(), Outbox())
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    url = f"http://127.0.0.1:{server.server_port}/mcp"
    legacy_headers = {
        "Authorization": "Bearer test-token", "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
        "MCP-Protocol-Version": "2024-11-05",
    }

    def post(payload: dict) -> dict:
        request = Request(url, data=json.dumps(payload).encode(), method="POST", headers=legacy_headers)
        with urlopen(request) as response:
            raw = response.read().decode()
        if raw.startswith("event:"):
            raw = raw.split("data: ", 1)[1].split("\n", 1)[0]
        return json.loads(raw)

    try:
        initialized = post({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05", "capabilities": {},
                "clientInfo": {"name": "legacy-sdk", "version": "1"},
            },
        })
        assert initialized["result"]["protocolVersion"] == "2024-11-05"

        listed = post({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        names = [tool["name"] for tool in listed["result"]["tools"]]
        assert "userio.channels.list" in names
        assert "userio.accounts.list" in names

        called = post({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {"name": "userio.channels.list", "arguments": {"channel": "telegram"}},
        })
        assert called["result"]["structuredContent"]["ok"] is True
        assert called["result"]["isError"] is False
        assert json.loads(called["result"]["content"][0]["text"])["ok"] is True
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=2)


def test_http_mcp_hybrid_client_metadata_stays_on_the_legacy_path(tmp_path) -> None:
    """Namespaced metadata with an older revision must not be treated as modern.

    A client that echoes the revision it negotiated into the namespaced
    per-request metadata is still a legacy client. The modern branch demands
    the routing headers of the 2026-07-28 revision, so entering it on the
    strength of the metadata alone rejected such a client with -32020.
    """
    service = UserIOService(SQLiteUserIOStore(tmp_path / "mcp-hybrid-http.sqlite3"), Generator(), Outbox())
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    url = f"http://127.0.0.1:{server.server_port}/mcp"
    headers = {
        "Authorization": "Bearer test-token", "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
        "MCP-Protocol-Version": "2025-06-18",
    }

    def post(payload: dict) -> dict:
        request = Request(url, data=json.dumps(payload).encode(), method="POST", headers=headers)
        with urlopen(request) as response:
            raw = response.read().decode()
        if raw.startswith("event:"):
            raw = raw.split("data: ", 1)[1].split("\n", 1)[0]
        return json.loads(raw)

    try:
        listed = post({
            "jsonrpc": "2.0", "id": 1, "method": "tools/list",
            "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "2025-06-18"}},
        })
        assert "error" not in listed, listed
        names = [tool["name"] for tool in listed["result"]["tools"]]
        assert "userio.accounts.list" in names
    finally:
        server.shutdown()
        server.server_close()
        thread.join(timeout=2)


def test_http_mcp_exclusions_apply_only_to_the_requesting_consumer(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    hermes_conversation_id, _ = service.receive(
        InboxMessage("telegram", "hermes-1", "Hermes", "own agent output", 1.0),
        route_id="telegram",
    )
    other_conversation_id, _ = service.receive(
        InboxMessage("telegram", "other-1", "Anna", "ordinary chat", 2.0),
        route_id="telegram",
    )
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()

    def list_chat_ids(*, ignored_chats: list[str] | None = None) -> set[str]:
        payload = {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "userio.channels.list", "arguments": {
                "channel": "telegram", "ignored_chats": ignored_chats or [],
            }},
        }
        headers = {"Authorization": "Bearer test-token", "Content-Type": "application/json"}
        request = Request(
            f"http://127.0.0.1:{server.server_port}/mcp",
            data=json.dumps(payload).encode(),
            method="POST",
            headers=headers,
        )
        with urlopen(request) as response:
            result = json.loads(response.read())["result"]["structuredContent"]
        return {str(chat["id"]) for chat in result["chats"]}

    try:
        assert list_chat_ids() == {hermes_conversation_id, other_conversation_id}
        assert list_chat_ids(ignored_chats=[hermes_conversation_id]) == {other_conversation_id}
        assert list_chat_ids() == {hermes_conversation_id, other_conversation_id}
    finally:
        server.shutdown()
        server.server_close()


def test_trusted_loopback_proxy_can_use_dashboard_api_but_not_mcp(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    server = ThreadingHTTPServer(
        ("127.0.0.1", 0),
        handler(service, token="test-token", trusted_proxy_token="proxy-secret"),
    )
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        proxy_headers = {
            "X-UserIO-Authenticated": "1", "X-UserIO-Proxy-Token": "proxy-secret",
        }
        inbox = Request(
            f"http://127.0.0.1:{server.server_port}/v1/inbox", headers=proxy_headers
        )
        with urlopen(inbox) as response:
            assert json.loads(response.read()) == {"messages": []}
        mcp = Request(
            f"http://127.0.0.1:{server.server_port}/mcp",
            data=b'{"jsonrpc":"2.0","id":1,"method":"tools/list"}',
            method="POST", headers=proxy_headers,
        )
        try:
            urlopen(mcp)
        except HTTPError as error:
            assert error.code == 401
        else:
            raise AssertionError("proxy header bypassed MCP bearer authentication")
    finally:
        server.shutdown()
        server.server_close()


def test_vk_identity_connect_does_not_claim_message_capabilities(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    server = ThreadingHTTPServer(
        ("127.0.0.1", 0),
        handler(
            service, token="test-token", vkid_app_id="54729441",
            trusted_proxy_token="proxy-secret",
        ),
    )
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    try:
        page = Request(base + "/vk/callback", headers={
            "X-UserIO-Authenticated": "1", "X-UserIO-Proxy-Token": "proxy-secret",
        })
        with urlopen(page) as response:
            assert response.status == 200
            assert b"54729441" in response.read()
        request = Request(
            base + "/v1/vk/accounts", data=b'{"user_id":"42","display_name":"VK Person"}',
            method="POST", headers={
                "X-UserIO-Authenticated": "1", "X-UserIO-Proxy-Token": "proxy-secret",
                "Content-Type": "application/json",
            },
        )
        with urlopen(request) as response:
            result = json.loads(response.read())
        assert result["mode"] == "vkid_identity_only"
        assert service._store.accounts()[0]["capabilities"] == []
        invalid = Request(base + "/v1/vk/accounts", data=b'{"user_id":"undefined"}',
                          method="POST", headers={
                              "X-UserIO-Authenticated": "1", "X-UserIO-Proxy-Token": "proxy-secret",
                              "Content-Type": "application/json"})
        with pytest.raises(HTTPError) as denied:
            urlopen(invalid)
        assert denied.value.code == 400
        assert not any(a["id"] == "vk:undefined" for a in service._store.accounts())
    finally:
        server.shutdown()
        server.server_close()


def test_accounts_can_be_removed_without_deleting_provider_data(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    try:
        request = Request(base + "/v1/accounts", data=b'{"id":"gmail:old","provider":"gmail:old","display_name":"Old","credential_ref":"gmail:old"}', method="POST", headers={"Authorization": "Bearer test-token", "Content-Type": "application/json"})
        with urlopen(request):
            pass
        request = Request(base + "/v1/accounts/gmail%3Aold", method="DELETE", headers={"Authorization": "Bearer test-token"})
        with urlopen(request) as response:
            assert json.loads(response.read())["deleted"] is True
        assert service._store.accounts() == []
    finally:
        server.shutdown()
        server.server_close()


def test_send_preference_is_per_authenticated_user(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    headers = {"Authorization":"Bearer test-token", "Content-Type":"application/json"}
    try:
        with urlopen(Request(base+"/v1/preferences/send", headers=headers)) as response:
            assert json.loads(response.read())["send_enabled"] is True
        with urlopen(Request(base+"/v1/preferences/send", data=b'{"enabled":false}', method="POST", headers=headers)) as response:
            assert json.loads(response.read())["send_enabled"] is False
        with urlopen(Request(base+"/v1/preferences/send", headers=headers)) as response:
            assert json.loads(response.read())["send_enabled"] is False
    finally:
        server.shutdown(); server.server_close()


def test_capability_preferences_are_per_user_and_enforced_for_reads(tmp_path) -> None:
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    base = f"http://127.0.0.1:{server.server_port}"
    headers = {"Authorization":"Bearer test-token", "Content-Type":"application/json"}
    try:
        with urlopen(Request(base+"/v1/preferences/capabilities", headers=headers)) as response:
            caps = json.loads(response.read())["capabilities"]
        assert caps == {"read": True, "subscribe": True, "download": True, "send": True}
        payload = b'{"capabilities":{"read":false,"download":false}}'
        with urlopen(Request(base+"/v1/preferences/capabilities", data=payload, method="POST", headers=headers)) as response:
            caps = json.loads(response.read())["capabilities"]
        assert caps["read"] is False and caps["download"] is False and caps["send"] is True
        try:
            urlopen(Request(base+"/v1/conversations", headers=headers))
        except HTTPError as error:
            assert error.code == 403
            assert json.loads(error.read())["error"] == "read_capability_disabled"
        else:
            raise AssertionError("read-disabled user could read conversations")
        with urlopen(Request(base+"/v1/preferences/capabilities", headers=headers)) as response:
            assert json.loads(response.read())["capabilities"]["read"] is False
    finally:
        server.shutdown(); server.server_close()


def test_pending_drafts_endpoint_lists_only_proposed_with_chat_context(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    cid, _ = service.receive(InboxMessage("telegram", "1", "alice", "hello", 1.0), route_id="telegram")
    pending = service.prepare_manual_message(
        cid, body="needs approval", request_id="http-pending-draft-0001")
    sent = service.prepare_manual_message(
        cid, body="already sent", request_id="http-pending-draft-0002")
    service._store.approve(sent.id, "receipt-1")

    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        request = Request(
            f"http://127.0.0.1:{server.server_port}/v1/drafts/pending",
            headers={"Authorization": "Bearer test-token"},
        )
        with urlopen(request) as response:
            payload = json.loads(response.read())
        assert [item["id"] for item in payload["drafts"]] == [pending.id]
        assert payload["drafts"][0]["conversation_id"] == cid
        assert payload["drafts"][0]["source"] == "telegram"
        assert payload["drafts"][0]["sender"] == "alice"
        assert payload["drafts"][0]["body"] == "needs approval"
    finally:
        server.shutdown()
        server.server_close()


def test_browser_notification_ack_marks_only_proposed_draft(tmp_path) -> None:
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    cid, _ = service.receive(InboxMessage("telegram", "browser-1", "alice", "hello", 1.0), route_id="telegram")
    pending = service.prepare_manual_message(
        cid, body="needs approval", request_id="http-browser-ack-0001")
    sent = service.prepare_manual_message(
        cid, body="sent", request_id="http-browser-ack-0002")
    service._store.approve(sent.id, "receipt")
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token="test-token"))
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    try:
        request = Request(
            f"http://127.0.0.1:{server.server_port}/v1/drafts/browser-notified",
            data=json.dumps({"draft_ids": [pending.id, sent.id]}).encode(), method="POST",
            headers={"Authorization": "Bearer test-token", "Content-Type": "application/json"},
        )
        with urlopen(request) as response:
            result = json.loads(response.read())
        assert result == {"ok": True, "marked": 1}
        assert service._store.draft_browser_notified(pending.id) is True
        assert service._store.draft_browser_notified(sent.id) is False
    finally:
        server.shutdown(); server.server_close()
