"""MCP Events extension (io.modelcontextprotocol/events): message.received over poll and webhook.

Pure helpers shape and decide; EventSubscriptions is the thin adapter over the store, the
secret vault and the webhook sender shared with the UI-configured webhook.
"""
from __future__ import annotations

import base64
import hashlib
import hmac
import json
import secrets
import time
from datetime import datetime, timezone
from typing import Any, Callable, Mapping

from .account_connections import ConnectorSecrets
from .contracts import UserPrincipal
from .error_formatting import ToolValidationError, format_tool_error, validate_tool_arguments
from .webhooks import EndpointError, endpoint_failure, http_failure, https_post, normalize_webhook_url

EXTENSION_ID = "io.modelcontextprotocol/events"
EVENT_NAME = "message.received"
EVENTS_METHODS = frozenset({"events/list", "events/poll", "events/stream", "events/subscribe", "events/unsubscribe"})
# The 2026-07-28 path repeats params.name in the Mcp-Name header for every method but list.
NAMED_METHODS = EVENTS_METHODS - {"events/list"}
MAX_EVENTS = 100
NEXT_POLL_MS = 30_000
MIN_TTL_MS, MAX_TTL_MS = 60_000, 86_400_000
MAX_SUBSCRIPTIONS = 20
MAX_ATTEMPTS = 6
VERIFIED_FOR = 3600.0
_PROVIDER = "webhook"

INVALID_PARAMS, NOT_FOUND, FORBIDDEN, EXHAUSTED = -32602, -32023, -32024, -32025
UNSUPPORTED, CALLBACK_ERROR = -32026, -32027

_INPUT_SCHEMA = {
    "type": "object",
    "properties": {
        "account_ref": {"type": "string", "description": "Only this account, as userio.channels.list names it"},
        "conversation_id": {"type": "string", "description": "Only this conversation"},
    },
    "additionalProperties": False,
}


class EventsError(Exception):
    def __init__(self, code: int, message: str, data: dict[str, Any] | None = None) -> None:
        super().__init__(message)
        self.code, self.message, self.data = code, message, data


def event_types() -> list[dict[str, Any]]:
    return [{
        "name": EVENT_NAME,
        "title": "Message received",
        "description": "A new incoming message in the caller's own conversations. Names the message; read it with userio tools.",
        "delivery": ["poll", "webhook"],
        "inputSchema": _INPUT_SCHEMA,
        "payloadSchema": {
            "type": "object",
            "properties": {
                "message_id": {"type": "string"}, "source": {"type": "string"},
                "conversation_id": {"type": "string"}, "sender": {"type": "string"},
                "received_at": {"type": "string", "format": "date-time"}, "account_ref": {"type": "string"},
            },
            "required": ["message_id", "source", "conversation_id", "sender", "received_at"],
            "additionalProperties": False,
        },
    }]


def _scoped(principal: UserPrincipal) -> bool:
    return (principal.messenger_accounts is not None or principal.messenger_grants is not None
            or principal.meeting_recorder)


def allowed(store: Any, principal: UserPrincipal | None) -> bool:
    """Events exist for a whole-account principal that may read and subscribe; never for scoped credentials."""
    return principal is not None and not _scoped(principal) and all(
        store.capability_enabled(name, user_id=principal.user_id) for name in ("read", "subscribe"))


def advertised(store: Any, principal: UserPrincipal | None) -> dict[str, Any]:
    """Both capability shapes clients look for: the OpenAI `events` object and the spec's extension id."""
    return {"events": {}, "extensions": {EXTENSION_ID: {}}} if allowed(store, principal) else {}


def validate_arguments(value: Any) -> dict[str, str]:
    """Subscription arguments: optional account_ref / conversation_id; absent or null means any."""
    if value is None:
        return {}
    arguments = {key: item for key, item in value.items() if item is not None} if isinstance(value, dict) else value
    normalized, _ = validate_tool_arguments(_INPUT_SCHEMA, arguments)
    return normalized


def matches(row: Mapping[str, Any], arguments: Mapping[str, str]) -> bool:
    return all(row.get(key) == value for key, value in arguments.items())


def next_delivery(rows: list[Mapping[str, Any]], arguments: Mapping[str, str],
                  retry_seq: int | None, attempts: int) -> Mapping[str, Any] | None:
    """Pick at most one POST per pass; a spent budget skips only its own event."""
    return next((row for row in rows if matches(row, arguments)
                 and not (row["seq"] == retry_seq and attempts >= MAX_ATTEMPTS)), None)


def occurrence(row: Mapping[str, Any]) -> dict[str, Any]:
    """The delivered event: ids, sender and time only, never message text."""
    received_at = _iso(row["received_at"], ms=True)
    data = {
        "message_id": str(row["message_id"]), "source": str(row["source"]),
        "conversation_id": str(row["conversation_id"]), "sender": str(row["sender"]), "received_at": received_at,
        **({"account_ref": str(row["account_ref"])} if row.get("account_ref") else {}),
    }
    return {"eventId": f"{data['source']}:{data['message_id']}", "name": EVENT_NAME, "timestamp": received_at, "data": data}


def _iso(seconds: float, *, ms: bool = False) -> str:
    moment = datetime.fromtimestamp(float(seconds), timezone.utc)
    return moment.strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z" if ms else moment.strftime("%Y-%m-%dT%H:%M:%SZ")


def parse_cursor(value: Any) -> tuple[int | None, bool]:
    """A stored position, or (None, True) when it cannot be resumed: start from now and say so."""
    if value is None:
        return None, False
    if isinstance(value, str) and value.isdecimal() and len(value) < 18:
        return int(value), False
    return None, True


def _milliseconds(value: Any, field: str, default: int) -> int:
    if value is None:
        return default
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise ValueError(f"{field} must be a non-negative integer")
    return value


def grant_ttl_ms(value: Any) -> int:
    """The server's grant is always finite: never under one minute, never over a day."""
    return max(MIN_TTL_MS, min(MAX_TTL_MS, _milliseconds(value, "ttlMs", MAX_TTL_MS)))


def validate_secret(value: Any) -> str:
    if not isinstance(value, str) or not value.startswith("whsec_"):
        raise ValueError("delivery.secret must start with whsec_")
    try:
        size = len(base64.b64decode(value.removeprefix("whsec_"), validate=True))
    except ValueError as error:
        raise ValueError("delivery.secret must be whsec_ followed by base64") from error
    if not 24 <= size <= 64:
        raise ValueError("delivery.secret must decode to 24-64 bytes")
    return value


def signed_headers(secret: str, *, webhook_id: str, timestamp: int, body: bytes,
                   subscription_id: str) -> dict[str, str]:
    """Standard Webhooks signature over "id.timestamp." plus the raw body."""
    key = base64.b64decode(secret.removeprefix("whsec_"))
    signature = "v1," + base64.b64encode(
        hmac.new(key, f"{webhook_id}.{int(timestamp)}.".encode() + bytes(body), hashlib.sha256).digest(),
    ).decode()
    return {
        "Content-Type": "application/json", "webhook-id": webhook_id, "webhook-timestamp": str(int(timestamp)),
        "webhook-signature": signature, "X-MCP-Subscription-Id": subscription_id,
    }


def subscription_id(user_id: str, url: str, arguments: Mapping[str, str]) -> str:
    key = json.dumps([user_id, url, EVENT_NAME, arguments], sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    return "sub_" + hashlib.sha256(key.encode()).hexdigest()[:24]


def _url(value: Any) -> str:
    try:
        return normalize_webhook_url(str(value or ""))
    except ValueError as error:
        raise ValueError("delivery.url must be an https address without credentials, query or fragment") from error


class EventSubscriptions:
    """events/list, poll, subscribe and unsubscribe for one store; delivery rechecks access before each POST."""

    def __init__(self, store: Any, *, sender: Callable[[str, bytes, Mapping[str, str]], int] | None = None,
                 clock: Callable[[], float] = time.time, vault: ConnectorSecrets | None = None) -> None:
        self.store = store
        self.sender = sender or https_post
        self.clock = clock
        self.vault = vault or ConnectorSecrets()
        # (user, url) -> verified until; a refresh with a rotated secret keeps the proof, a restart verifies again.
        self._verified: dict[tuple[str, str], float] = {}

    def dispatch(self, method: str, params: Mapping[str, Any], principal: UserPrincipal | None) -> dict[str, Any]:
        try:
            if method == "events/list":
                return {"resultType": "complete", "events": event_types() if allowed(self.store, principal) else []}
            if method == "events/stream":
                raise EventsError(UNSUPPORTED, "Delivery mode is not supported", {"feature": "deliveryMode", "value": "push"})
            if params.get("name") != EVENT_NAME:
                raise EventsError(NOT_FOUND, "Unknown event type", {"kind": "event"})
            arguments = validate_arguments(params.get("arguments"))
            if method == "events/poll":
                if not allowed(self.store, principal):
                    raise EventsError(FORBIDDEN, "Events are not available for this account")
                return self._poll(principal, params, arguments)
            if not allowed(self.store, principal) or principal.read_only:
                raise EventsError(FORBIDDEN, "Webhook subscriptions are not allowed for this credential")
            if method == "events/subscribe":
                return self._subscribe(principal, params, arguments)
            return self._unsubscribe(principal, params, arguments)
        except EventsError:
            raise
        except ToolValidationError as error:
            raise EventsError(INVALID_PARAMS, format_tool_error(error)) from error
        except ValueError as error:
            raise EventsError(INVALID_PARAMS, str(error)) from error
        except EndpointError as error:
            raise EventsError(CALLBACK_ERROR, "Callback endpoint could not be verified", {"reason": error.reason}) from error

    def _poll(self, principal: UserPrincipal, params: Mapping[str, Any], arguments: Mapping[str, str]) -> dict[str, Any]:
        after, truncated = parse_cursor(params.get("cursor"))
        if after is None:
            after = int(self.store.webhook_event_head(user_id=principal.user_id))
        limit = _milliseconds(params.get("maxEvents"), "maxEvents", MAX_EVENTS)
        if not 1 <= limit <= MAX_EVENTS:
            raise ValueError(f"maxEvents must be between 1 and {MAX_EVENTS}")
        page = self.store.workspace_events(after=after, limit=limit, user_id=principal.user_id)
        rows = page["events"]
        events = [occurrence(row) for row in rows if matches(row, arguments)]
        # The page was read whole: its last row is the new position, whether or not it matched.
        cursor = int(rows[-1]["seq"]) if rows else after
        return {
            "resultType": "complete", "events": events, "cursor": str(cursor), "truncated": truncated,
            "hasMore": len(rows) == limit, "nextPollMs": NEXT_POLL_MS,
        }

    def _subscribe(self, principal: UserPrincipal, params: Mapping[str, Any], arguments: Mapping[str, str]) -> dict[str, Any]:
        delivery = params.get("delivery")
        if not isinstance(delivery, dict):
            raise ValueError("delivery is required for webhook subscriptions")
        if delivery.get("mode") != "webhook":
            raise EventsError(UNSUPPORTED, "Delivery mode is not supported", {"feature": "deliveryMode", "value": str(delivery.get("mode"))})
        url, secret = _url(delivery.get("url")), validate_secret(delivery.get("secret"))
        sub_id = subscription_id(principal.user_id, url, arguments)
        cursor, truncated = parse_cursor(params.get("cursor"))
        if cursor is None:
            cursor = int(self.store.webhook_event_head(user_id=principal.user_id))
        ttl = grant_ttl_ms(params.get("ttlMs"))
        self._verify(principal.user_id, url, secret, sub_id)
        if not allowed(self.store, principal):
            raise EventsError(FORBIDDEN, "Webhook subscriptions are not allowed for this credential")
        now = self.clock()
        expires_at = (int(now * 1000) + ttl) / 1000
        secret_ref = self.vault.save({
            "provider": _PROVIDER, "user_id": principal.user_id, "kind": "mcp-events-subscription", "signing_secret": secret,
        })
        try:
            saved = self.store.save_event_subscription(
                subscription_id=sub_id, user_id=principal.user_id, arguments_json=json.dumps(arguments, sort_keys=True),
                endpoint=url, secret_ref=secret_ref, cursor=cursor, expires_at=expires_at,
                now=now, limit=MAX_SUBSCRIPTIONS,
            )
        except Exception:
            self._erase(secret_ref, principal.user_id)
            raise
        if saved is None:
            self._erase(secret_ref, principal.user_id)
            raise EventsError(EXHAUSTED, "Too many event subscriptions", {"limit": "subscriptions", "max": MAX_SUBSCRIPTIONS})
        cursor, renewed, replaced_secret = saved
        if replaced_secret is not None:
            self._erase(replaced_secret, principal.user_id)
        return {"resultType": "complete", "id": sub_id, "refreshBefore": _iso(expires_at, ms=not expires_at.is_integer()),
                "cursor": str(cursor), "truncated": truncated and not renewed}

    def _unsubscribe(self, principal: UserPrincipal, params: Mapping[str, Any], arguments: Mapping[str, str]) -> dict[str, Any]:
        delivery = params.get("delivery")
        sub_id = subscription_id(principal.user_id, _url(delivery.get("url") if isinstance(delivery, dict) else None), arguments)
        secret_ref = self.store.delete_event_subscription(sub_id, user_id=principal.user_id)
        if secret_ref is None:
            raise EventsError(NOT_FOUND, "No subscription matches this key", {"kind": "subscription"})
        self._erase(secret_ref, principal.user_id)
        return {}

    def _verify(self, user_id: str, url: str, secret: str, sub_id: str) -> None:
        """Prove the endpoint is controlled before any delivery; cached per (user, url)."""
        key = (user_id, url)
        if self._verified.get(key, 0.0) > self.clock():
            return
        nonce = secrets.token_urlsafe(24)
        body = json.dumps({"type": "verification", "challenge": nonce}, separators=(",", ":")).encode()
        headers = signed_headers(secret, webhook_id="msg_verification_" + secrets.token_hex(8),
                                 timestamp=int(self.clock()), body=body, subscription_id=sub_id)
        try:
            reply = self.sender(url, body, headers)
        except EndpointError:
            raise
        except (OSError, ValueError) as error:
            raise endpoint_failure(error) from error
        if not 200 <= int(reply) < 300:
            raise http_failure(int(reply))
        try:
            payload = json.loads(bytes(getattr(reply, "body", b"")))
        except ValueError:
            payload = None
        echoed = payload.get("challenge") if isinstance(payload, dict) else None
        if not isinstance(echoed, str) or not hmac.compare_digest(echoed.encode(), nonce.encode()):
            raise EndpointError("challenge_failed")
        self._verified[key] = self.clock() + VERIFIED_FOR

    def deliver_due(self) -> int:
        """One delivery pass; returns how many events were delivered."""
        now = self.clock()
        for row in self.store.lapsed_event_subscriptions(now=now):
            self._forget(row)
        delivered = 0
        for row in self.store.due_event_subscriptions(now=now):
            if self._active(row):
                delivered += self._pump(row)
        return delivered

    def _active(self, row: Mapping[str, Any]) -> bool:
        current = self.store.event_subscription(row["id"], user_id=row["user_id"])
        if current is None or current["secret_ref"] != row["secret_ref"]:
            return False
        if float(current["expires_at"]) <= self.clock() or not all(
            self.store.capability_enabled(name, user_id=row["user_id"]) for name in ("read", "subscribe")
        ):
            self._forget(row)
            return False
        return True

    def _pump(self, row: Mapping[str, Any]) -> int:
        arguments = json.loads(str(row["arguments_json"]))
        cursor = int(row["cursor"])
        page = self.store.workspace_events(after=cursor, limit=MAX_EVENTS, user_id=row["user_id"])
        event = next_delivery(page["events"], arguments, row["retry_seq"], int(row["attempt_count"]))
        retry_seq, attempts, error, delivered = None, 0, "", False
        if event is None:
            rows = page["events"]
            cursor = max(cursor, int(rows[-1]["seq"]) if len(rows) == MAX_EVENTS else int(page["head"]))
            if cursor == int(row["cursor"]) and not row["attempt_count"]:
                return 0
        else:
            try:
                secret = self._secret(row)
            except OSError:
                # A transient vault I/O failure is not proof that the secret is gone.
                # Preserve the cursor and retry this subscription after a short delay.
                self.store.defer_event_subscription_delivery(
                    row["id"], user_id=row["user_id"], generation=row["generation"],
                    error="secret_store_unavailable", now=self.clock(),
                )
                return 0
            if secret is None:
                self._forget(row)
                return 0
            if not self._active(row):
                return 0
            seq = int(event["seq"])
            cursor = seq
            try:
                self._deliver(row, event, secret)
                delivered = True
            except EndpointError as failure:
                error = failure.reason
                if failure.retryable:
                    retry_seq = seq
                    attempts = (int(row["attempt_count"]) if row["retry_seq"] == seq else 0) + 1
                    cursor = seq - 1
        self.store.record_event_subscription_delivery(
            row["id"], user_id=row["user_id"], generation=row["generation"], cursor=cursor,
            attempts=attempts, retry_seq=retry_seq, error=error, now=self.clock(), delivered=delivered,
        )
        return int(delivered)

    def _deliver(self, row: Mapping[str, Any], event: Mapping[str, Any], secret: str) -> None:
        data = occurrence(event)
        body = json.dumps({**data, "cursor": str(int(event["seq"]))}, ensure_ascii=False, separators=(",", ":")).encode()
        # Stable across retries of one event on one subscription; never derived from eventId (spec).
        webhook_id = "msg_" + hashlib.sha256(f"{row['id']}\0{int(event['seq'])}".encode()).hexdigest()[:32]
        headers = signed_headers(secret, webhook_id=webhook_id, timestamp=int(self.clock()), body=body,
                                 subscription_id=str(row["id"]))
        try:
            status = int(self.sender(str(row["endpoint"]), body, headers))
        except EndpointError:
            raise
        except (OSError, ValueError) as error:
            raise endpoint_failure(error) from error
        if not 200 <= status < 300:
            raise http_failure(status)

    def _secret(self, row: Mapping[str, Any]) -> str | None:
        try:
            return str(self.vault.load(str(row["secret_ref"]), user_id=str(row["user_id"]), provider=_PROVIDER)["signing_secret"])
        except (FileNotFoundError, ValueError, KeyError):
            return None

    def _forget(self, row: Mapping[str, Any]) -> None:
        secret_ref = self.store.delete_event_subscription(
            row["id"], user_id=row["user_id"], expected_secret=row["secret_ref"],
        )
        if secret_ref is not None:
            self._erase(secret_ref, row["user_id"])

    def _erase(self, secret_ref: str, user_id: str) -> None:
        try:
            self.vault.delete(secret_ref, user_id=user_id, provider=_PROVIDER)
        except (OSError, ValueError):
            pass  # the subscription is gone; nothing references the secret any more
