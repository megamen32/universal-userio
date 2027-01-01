"""MCP Events extension (io.modelcontextprotocol/events): message.received over poll and webhook.

The webhook receiver is a stand-in for the subscriber's HTTPS endpoint. It keeps the raw
bodies so signatures are verified independently, over the real /mcp HTTP boundary.
"""
from __future__ import annotations

import base64
import hashlib
import hmac
import json
import secrets
import ssl
import threading
from http.server import ThreadingHTTPServer
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import pytest

from universal_userio.account_connections import ConnectorSecrets
from universal_userio.contracts import InboxMessage, UserPrincipal
from universal_userio.http_api import handler
from universal_userio.mcp_events import (
    EVENT_NAME, EXTENSION_ID, MAX_ATTEMPTS, EventSubscriptions, grant_ttl_ms, matches, parse_cursor,
    signed_headers, subscription_id, validate_secret,
)
from universal_userio.service import UserIOService
from universal_userio.store import SQLiteUserIOStore
from universal_userio.webhooks import Reply, WebhookDeliveryWorker, endpoint_failure

ALICE_URL, BOB_URL = "https://alice.example/hooks", "https://bob.example/hooks"


class Generator:
    def suggest(self, **_kwargs):
        return "offline fixture"


class Outbox:
    def send_reply(self, **_kwargs):
        raise AssertionError("events must never send")


class Receiver:
    """Stands in for a subscriber's HTTPS endpoint: keeps raw bodies, echoes the challenge."""

    def __init__(self, *, echo=True, status=200):
        self.secret = "whsec_" + base64.b64encode(secrets.token_bytes(32)).decode()
        self.echo, self.status, self.bodies, self.headers = echo, status, [], []

    def __call__(self, url, body, headers):
        self.bodies.append(body)
        self.headers.append(dict(headers))
        payload = json.loads(body)
        if payload.get("type") == "verification":
            return Reply(200, json.dumps({"challenge": payload["challenge"] if self.echo else "wrong"}).encode())
        return Reply(self.status, b"")


def assert_signed(raw: bytes, headers: dict, secret: str) -> None:
    key = base64.b64decode(secret.removeprefix("whsec_"))
    signed = f"{headers['webhook-id']}.{headers['webhook-timestamp']}.".encode() + raw
    expected = "v1," + base64.b64encode(hmac.new(key, signed, hashlib.sha256).digest()).decode()
    assert hmac.compare_digest(headers["webhook-signature"], expected)
    assert headers["Content-Type"] == "application/json"


def mcp(base, token, method, params=None, *, headers=None):
    data = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params or {}}).encode()
    request = Request(base + "/mcp", data=data, method="POST", headers={
        "Authorization": f"Bearer {token}", "Content-Type": "application/json", **(headers or {}),
    })
    try:
        with urlopen(request) as response:
            return response.status, json.loads(response.read())
    except HTTPError as error:
        return error.code, json.loads(error.read())


def serve(service, *, worker=None, token="test-token"):
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler(service, token=token, webhook_delivery=worker))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server, f"http://127.0.0.1:{server.server_port}"


def subscription(url, secret, **extra):
    return {"name": EVENT_NAME, "arguments": {}, "delivery": {"mode": "webhook", "url": url, "secret": secret}, **extra}


def test_webhook_and_poll_deliver_only_the_own_users_messages_and_stop_after_revocation(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    alice, alice_token = store.create_user("alice", "alice-password")
    bob, bob_token = store.create_user("bob", "bob-password")
    for user in (alice, bob):
        store.bind_channel_route(user_id=user.user_id, source="telegram", route_id="telegram")
    alice_hook, bob_hook = Receiver(), Receiver()
    hooks = {ALICE_URL: alice_hook, BOB_URL: bob_hook}
    worker = WebhookDeliveryWorker(
        store, vault=ConnectorSecrets(tmp_path / "secrets"),
        sender=lambda url, body, headers: hooks[url](url, body, headers),
    )
    server, base = serve(service, worker=worker, token="service-token")

    def receive(user, message_id, sender, text):
        service.receive(
            InboxMessage("telegram", message_id, sender, text, 1000.0, conversation_kind="direct"),
            route_id="telegram", user_id=user.user_id,
        )

    try:
        # Both users subscribe; each callback is verified exactly once and a refresh is not.
        ids = {}
        for token, url in ((alice_token, ALICE_URL), (bob_token, BOB_URL)):
            status, reply = mcp(base, token, "events/subscribe", subscription(url, hooks[url].secret))
            assert status == 200 and "error" not in reply, reply
            ids[url] = reply["result"]["id"]
            assert ids[url].startswith("sub_") and reply["result"]["truncated"] is False
            assert [json.loads(body)["type"] for body in hooks[url].bodies] == ["verification"]
            assert_signed(hooks[url].bodies[0], hooks[url].headers[0], hooks[url].secret)
            assert hooks[url].headers[0]["X-MCP-Subscription-Id"] == ids[url]
        status, reply = mcp(base, alice_token, "events/subscribe", subscription(
            ALICE_URL, alice_hook.secret, arguments={"conversation_id": "other-chat"},
        ))
        assert reply["result"]["id"] != ids[ALICE_URL]
        assert len(alice_hook.bodies) == 1

        # A new message of Alice reaches only Alice's hook, signed, exactly once, without text.
        receive(alice, "a-1", "anna", "top secret text")
        assert worker.run_once() == 1
        assert worker.run_once() == 0
        assert (len(alice_hook.bodies), len(bob_hook.bodies)) == (2, 1)
        raw, headers = alice_hook.bodies[1], alice_hook.headers[1]
        assert_signed(raw, headers, alice_hook.secret)
        event = json.loads(raw)
        assert headers["X-MCP-Subscription-Id"] == ids[ALICE_URL]
        assert headers["webhook-id"].startswith("msg_")
        assert event["eventId"] == "telegram:a-1" and event["name"] == EVENT_NAME
        assert event["data"]["message_id"] == "a-1" and event["data"]["sender"] == "anna"
        assert event["data"]["conversation_id"] and event["data"]["source"] == "telegram"
        assert event["timestamp"] == "1970-01-01T00:16:40.000Z" == event["data"]["received_at"]
        assert "top secret text" not in raw.decode() and "text" not in event["data"]

        # Bob polls: a null cursor starts from now; after a gap every missed message comes back once.
        status, reply = mcp(base, bob_token, "events/poll", {"name": EVENT_NAME, "cursor": None})
        cursor = reply["result"]["cursor"]
        assert reply["result"]["events"] == [] and reply["result"]["hasMore"] is False
        for number in (1, 2):
            receive(bob, f"b-{number}", "ben", f"bob {number}")
        receive(alice, "a-2", "anna", "alice again")
        assert worker.run_once() == 2  # one POST per subscription in each pass
        assert worker.run_once() == 1
        status, reply = mcp(base, bob_token, "events/poll", {"name": EVENT_NAME, "cursor": cursor})
        assert [item["eventId"] for item in reply["result"]["events"]] == ["telegram:b-1", "telegram:b-2"]
        status, again = mcp(base, bob_token, "events/poll", {"name": EVENT_NAME, "cursor": reply["result"]["cursor"]})
        assert again["result"]["events"] == []
        assert [json.loads(body)["eventId"] for body in bob_hook.bodies[1:]] == ["telegram:b-1", "telegram:b-2"]
        assert [json.loads(body)["eventId"] for body in alice_hook.bodies[1:]] == ["telegram:a-1", "telegram:a-2"]

        # Revoking Alice's push capability ends her subscription: nothing more reaches her.
        store.set_user_capability("subscribe", False, user_id=alice.user_id)
        receive(alice, "a-3", "anna", "after revoke")
        worker.run_once()
        assert len(alice_hook.bodies) == 3
        assert store.event_subscriptions_count(user_id=alice.user_id) == 0
        assert len(list((tmp_path / "secrets").iterdir())) == 1
        assert mcp(base, alice_token, "events/poll", {"name": EVENT_NAME, "cursor": None})[1]["error"]["code"] == -32024
        assert mcp(base, alice_token, "events/list")[1]["result"]["events"] == []
        assert mcp(base, alice_token, "events/subscribe", subscription(ALICE_URL, alice_hook.secret))[1]["error"]["code"] == -32024
        assert len(alice_hook.bodies) == 3
        status, stopped = mcp(base, bob_token, "events/unsubscribe", {
            "name": EVENT_NAME, "arguments": {}, "delivery": {"url": BOB_URL},
        })
        assert status == 200 and stopped["result"] == {}
        assert store.event_subscriptions_count(user_id=bob.user_id) == 0
        assert list((tmp_path / "secrets").iterdir()) == []
        assert mcp(base, bob_token, "events/unsubscribe", {
            "name": EVENT_NAME, "delivery": {"url": BOB_URL},
        })[1]["error"] == {"code": -32023, "message": "No subscription matches this key", "data": {"kind": "subscription"}}
    finally:
        server.shutdown()
        server.server_close()
        store.close()


def test_old_initialize_client_keeps_tools_events_and_legacy_resource_subscription(tmp_path):
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    server, base = serve(service)
    try:
        status, reply = mcp(base, "test-token", "initialize", {
            "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "old-client", "version": "1"},
        })
        assert status == 200
        assert reply["result"]["protocolVersion"] == "2024-11-05"
        assert reply["result"]["capabilities"] == {
            "tools": {"listChanged": False},
            "resources": {"subscribe": True, "listChanged": False},
            "events": {},
            "extensions": {EXTENSION_ID: {}},
        }
        assert "error" not in mcp(base, "test-token", "tools/list")[1]
        called = mcp(base, "test-token", "tools/call", {"name": "userio.channels.list", "arguments": {}})[1]
        assert called["result"]["isError"] is False
        subscribed = mcp(base, "test-token", "resources/subscribe", {"uri": "userio://inbox/unread"})[1]
        assert subscribed["result"] == {}
        unsubscribed = mcp(base, "test-token", "resources/unsubscribe", {"uri": "userio://inbox/unread"})[1]
        assert unsubscribed["result"] == {}
        listed = mcp(base, "test-token", "events/list")[1]["result"]
        assert [(item["name"], item["delivery"]) for item in listed["events"]] == [(EVENT_NAME, ["poll", "webhook"])]
        polled = mcp(base, "test-token", "events/poll", {"name": EVENT_NAME, "cursor": None})[1]["result"]
        assert polled["events"] == [] and polled["resultType"] == "complete"
    finally:
        server.shutdown()
        server.server_close()


def test_modern_client_sees_the_extension_and_must_name_the_event_in_the_header(tmp_path):
    service = UserIOService(SQLiteUserIOStore(tmp_path / "userio.sqlite3"), Generator(), Outbox())
    server, base = serve(service)
    meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientCapabilities": {"extensions": {EXTENSION_ID: {}}}}
    modern = {"MCP-Protocol-Version": "2026-07-28"}
    try:
        status, reply = mcp(base, "test-token", "server/discover", {"_meta": meta},
                            headers={"Mcp-Method": "server/discover", **modern})
        assert reply["result"]["capabilities"]["extensions"] == {EXTENSION_ID: {}}
        status, reply = mcp(base, "test-token", "events/poll", {"name": EVENT_NAME, "cursor": None, "_meta": meta},
                            headers={"Mcp-Method": "events/poll", **modern})
        assert status == 400 and reply["error"]["code"] == -32020
        status, reply = mcp(base, "test-token", "events/poll", {"name": EVENT_NAME, "cursor": None, "_meta": meta},
                            headers={"Mcp-Method": "events/poll", "Mcp-Name": EVENT_NAME, **modern})
        assert status == 200 and reply["result"]["resultType"] == "complete" and reply["result"]["events"] == []
        status, reply = mcp(base, "test-token", "events/stream", {"name": EVENT_NAME, "_meta": meta},
                            headers={"Mcp-Method": "events/stream", "Mcp-Name": EVENT_NAME, **modern})
        assert reply["error"]["code"] == -32026 and reply["error"]["data"] == {"feature": "deliveryMode", "value": "push"}
    finally:
        server.shutdown()
        server.server_close()


def test_subscribe_rejects_bad_input_and_reports_callback_failures_by_category(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    outcomes = {
        "https://refused.example/hook": ConnectionRefusedError("refused"),
        "https://timeout.example/hook": TimeoutError("slow"),
        "https://tls.example/hook": ssl.SSLCertVerificationError("bad cert"),
    }
    hooks = {
        "https://down.example/hook": lambda url, body, headers: Reply(500, b""),  # fails the verification itself
        "https://silent.example/hook": Receiver(echo=False),
        "https://nonobject.example/hook": lambda url, body, headers: Reply(200, b"[]"),
    }

    def sender(url, body, headers):
        if url in outcomes:
            raise outcomes[url]
        return hooks[url](url, body, headers)

    secret = Receiver().secret
    server, base = serve(service, worker=WebhookDeliveryWorker(
        store, vault=ConnectorSecrets(tmp_path / "secrets"), sender=sender,
    ))
    try:
        def subscribe(**changes):
            params = subscription("https://ok.example/hook", secret)
            params.update(changes)
            if "delivery" in changes:
                params["delivery"] = {**subscription("https://ok.example/hook", secret)["delivery"], **changes["delivery"]}
            status, reply = mcp(base, "test-token", "events/subscribe", params)
            return status, reply.get("error")

        status, bad = subscribe(delivery={"url": "http://plain.example/hook"})
        assert status == 200 and bad["code"] == -32602 and "https" in bad["message"]
        assert subscribe(delivery={"secret": "nope"})[1]["code"] == -32602
        assert subscribe(name="comment.created")[1] == {
            "code": -32023, "message": "Unknown event type", "data": {"kind": "event"},
        }
        assert subscribe(arguments={"sender": "*"})[1]["code"] == -32602
        assert subscribe(delivery={"mode": "push"})[1]["data"] == {"feature": "deliveryMode", "value": "push"}
        reasons = {
            "https://refused.example/hook": "connection_refused", "https://timeout.example/hook": "timeout",
            "https://tls.example/hook": "tls_error", "https://down.example/hook": "http_5xx",
            "https://silent.example/hook": "challenge_failed", "https://nonobject.example/hook": "challenge_failed",
        }
        for url, reason in reasons.items():
            status, failure = subscribe(delivery={"url": url})
            assert (failure["code"], failure["data"]) == (-32027, {"reason": reason}), url
        assert store.event_subscriptions_count(user_id=store.owner().user_id) == 0
        store.set_user_capability("subscribe", False, user_id=store.owner().user_id)
        assert mcp(base, "test-token", "events/list")[1]["result"]["events"] == []
    finally:
        server.shutdown()
        server.server_close()
        store.close()


def test_failed_delivery_backs_off_then_abandons_and_gone_receivers_are_not_retried(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    owner = store.owner().user_id
    now = [1000.0]
    hook = Receiver(status=500)
    events = EventSubscriptions(store, sender=hook, clock=lambda: now[0], vault=ConnectorSecrets(tmp_path / "secrets"))
    created = events.dispatch("events/subscribe", subscription(ALICE_URL, hook.secret), UserPrincipal(owner, "owner", "owner"))
    assert created["refreshBefore"] == "1970-01-02T00:16:40Z" and created["cursor"] == "0"
    # Telegram peers that are not numeric would be "unknown" chats, which the workspace policy denies by default.
    service.receive(InboxMessage("telegram", "m-1", "anna", "one", 1001.0, conversation_kind="direct"), route_id="telegram")
    service.receive(InboxMessage("telegram", "m-2", "anna", "two", 1002.0, conversation_kind="direct"), route_id="telegram")

    assert events.deliver_due() == 0
    row = store.event_subscription(created["id"])
    assert (row["attempt_count"], row["last_error"], row["cursor"]) == (1, "http_5xx", 0)
    assert events.deliver_due() == 0 and len(hook.bodies) == 2  # not due yet: no tight retry loop
    for attempt in range(2, MAX_ATTEMPTS + 1):
        now[0] += 1000.0
        assert events.deliver_due() == 0
        assert store.event_subscription(created["id"])["attempt_count"] == attempt
    now[0] += 1000.0
    events.deliver_due()  # m-1 spent its retry budget and is abandoned; m-2 starts its own attempts
    row = store.event_subscription(created["id"])
    assert (row["attempt_count"], row["cursor"], row["last_error"]) == (1, 1, "http_5xx")
    assert len(hook.bodies) == 2 + MAX_ATTEMPTS

    events.sender = Receiver(status=410)
    now[0] += 1000.0
    events.deliver_due()
    row = store.event_subscription(created["id"])
    assert (row["attempt_count"], row["cursor"], row["last_error"]) == (0, 2, "http_4xx")
    assert events.deliver_due() == 0 and store.event_subscription(created["id"])["cursor"] == 2


def test_refresh_keeps_the_cursor_skips_verification_and_replaces_the_secret(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    hook = Receiver()
    events = EventSubscriptions(store, sender=hook, vault=ConnectorSecrets(tmp_path / "secrets"))
    owner = store.owner()
    first = events.dispatch("events/subscribe", subscription(ALICE_URL, hook.secret), owner)
    service.receive(InboxMessage("telegram", "m-1", "anna", "one", 1001.0, conversation_kind="direct"), route_id="telegram")
    assert events.deliver_due() == 1

    hook.secret = "whsec_" + base64.b64encode(secrets.token_bytes(24)).decode()
    refreshed = events.dispatch("events/subscribe", subscription(ALICE_URL, hook.secret), owner)
    assert refreshed["id"] == first["id"] and refreshed["cursor"] == "1"
    assert len(hook.bodies) == 2  # one verification, one delivery: a refresh is not verified again
    assert len(list((tmp_path / "secrets").iterdir())) == 1  # the replaced secret is erased

    service.receive(InboxMessage("telegram", "m-2", "anna", "two", 1002.0, conversation_kind="direct"), route_id="telegram")
    assert events.deliver_due() == 1
    assert_signed(hook.bodies[2], hook.headers[2], hook.secret)  # signed with the new secret
    assert [json.loads(body)["eventId"] for body in hook.bodies[1:]] == ["telegram:m-1", "telegram:m-2"]


def test_in_flight_delivery_cannot_advance_recreated_subscription(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    owner = UserPrincipal(store.owner().user_id, "owner", "owner")
    now = [1000.0]
    hook = Receiver()
    params = subscription(ALICE_URL, hook.secret, cursor="0", ttlMs=60_000)

    def sender(url, body, headers):
        if "eventId" in json.loads(body):
            now[0] += 61  # the old subscription lapses while the receiver handles the POST
            events.dispatch("events/subscribe", params, owner)
        return hook(url, body, headers)

    vault = ConnectorSecrets(tmp_path / "secrets")
    events = EventSubscriptions(store, sender=sender, clock=lambda: now[0], vault=vault)
    created = events.dispatch("events/subscribe", params, owner)
    assert created["refreshBefore"] == "1970-01-01T00:17:40Z"
    stale = store.event_subscription(created["id"])
    service.receive(InboxMessage("telegram", "m-1", "anna", "one", 1001.0, conversation_kind="direct"), route_id="telegram")
    assert events.deliver_due() == 1
    events._forget(stale)  # another pass may have selected the old row for cleanup
    current = store.event_subscription(created["id"])
    assert current["cursor"] == 0 and current["secret_ref"] != stale["secret_ref"]
    assert len(list(vault.root.iterdir())) == 1
    store.close()



def test_transient_secret_store_failure_preserves_cursor_and_does_not_block_other_subscriptions(tmp_path):
    store = SQLiteUserIOStore(tmp_path / "userio.sqlite3")
    service = UserIOService(store, Generator(), Outbox())
    owner = UserPrincipal(store.owner().user_id, "owner", "owner")
    now = [1000.0]
    hooks = {ALICE_URL: Receiver(), BOB_URL: Receiver()}

    class FailOnceVault:
        def __init__(self):
            self.storage = ConnectorSecrets(tmp_path / "secrets")
            self.failed_ref = None
            self.failed = False

        def save(self, record):
            return self.storage.save(record)

        def load(self, reference, **kwargs):
            if reference == self.failed_ref and not self.failed:
                self.failed = True
                raise OSError("temporary vault I/O failure")
            return self.storage.load(reference, **kwargs)

        def delete(self, reference, **kwargs):
            return self.storage.delete(reference, **kwargs)

    vault = FailOnceVault()
    events = EventSubscriptions(
        store,
        sender=lambda url, body, headers: hooks[url](url, body, headers),
        clock=lambda: now[0],
        vault=vault,
    )
    created = {}
    for url, hook in hooks.items():
        created[url] = events.dispatch(
            "events/subscribe", subscription(url, hook.secret, cursor="0", ttlMs=60_000), owner,
        )
    failing_id = created[ALICE_URL]["id"]
    stale = store.event_subscription(failing_id)
    vault.failed_ref = stale["secret_ref"]

    service.receive(
        InboxMessage("telegram", "vault-retry-1", "anna", "one", 1001.0, conversation_kind="direct"),
        route_id="telegram",
    )

    assert events.deliver_due() == 1
    pending = store.event_subscription(failing_id)
    assert pending is not None
    assert pending["cursor"] == 0
    assert pending["attempt_count"] == 0
    assert pending["last_error"] == "secret_store_unavailable"
    assert pending["next_attempt_at"] == now[0] + 30.0
    assert [json.loads(body).get("eventId") for body in hooks[BOB_URL].bodies[1:]] == ["telegram:vault-retry-1"]

    now[0] += 31.0
    assert events.deliver_due() == 1
    recovered = store.event_subscription(failing_id)
    assert recovered is not None and recovered["cursor"] > 0
    assert [json.loads(body).get("eventId") for body in hooks[ALICE_URL].bodies[1:]] == ["telegram:vault-retry-1"]
    store.close()

def test_pure_event_helpers():
    assert endpoint_failure(ssl.SSLError("x")).reason == "tls_error"
    assert endpoint_failure(TimeoutError("x")).reason == "timeout"
    assert endpoint_failure(ConnectionRefusedError("x")).reason == "connection_refused"
    assert endpoint_failure(ValueError("local")).reason == "connection_refused"
    for size in (24, 64):
        secret = "whsec_" + base64.b64encode(secrets.token_bytes(size)).decode()
        assert validate_secret(secret) == secret
    for value in ("", "nope", "whsec_", "whsec_" + base64.b64encode(secrets.token_bytes(8)).decode(),
                  "whsec_" + base64.b64encode(secrets.token_bytes(65)).decode(), "whsec_!!!", None):
        with pytest.raises(ValueError):
            validate_secret(value)
    secret = "whsec_" + base64.b64encode(secrets.token_bytes(24)).decode()
    body = b'{"eventId":"telegram:1"}'
    headers = signed_headers(secret, webhook_id="msg_1", timestamp=7, body=body, subscription_id="sub_1")
    assert_signed(body, headers, secret)
    assert (headers["webhook-id"], headers["webhook-timestamp"], headers["X-MCP-Subscription-Id"]) == ("msg_1", "7", "sub_1")
    first = subscription_id("u", ALICE_URL, {"account_ref": "a", "conversation_id": "c"})
    assert first == subscription_id("u", ALICE_URL, {"conversation_id": "c", "account_ref": "a"})
    assert first != subscription_id("other", ALICE_URL, {"account_ref": "a", "conversation_id": "c"})
    assert parse_cursor(None) == (None, False) and parse_cursor("42") == (42, False)
    assert parse_cursor("not-a-cursor") == (None, True)
    assert grant_ttl_ms(None) == grant_ttl_ms(10**12) == 86_400_000
    assert grant_ttl_ms(1000) == grant_ttl_ms(60_000) == 60_000
    row = {"account_ref": "telegram:1", "conversation_id": "c1"}
    assert matches(row, {}) and matches(row, {"conversation_id": "c1"}) and not matches(row, {"account_ref": "x"})
