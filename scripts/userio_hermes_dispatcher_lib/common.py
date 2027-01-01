"""Shared dispatcher presentation and JSON transport helpers."""

from __future__ import annotations

import json
import math
import os
import re
import time
import urllib.error
import urllib.parse
import urllib.request
from typing import Any, Callable

NOTICE_ORIGINAL_TEXT_MAX_BYTES = 100_000


def _configured_http_link(env_key: str) -> str:
    """Optional operator-owned presentation link; never a network destination."""
    value = os.environ.get(env_key, "").strip()
    if not value or any(char.isspace() for char in value):
        return ""
    try:
        parsed = urllib.parse.urlsplit(value)
        if parsed.scheme not in ("http", "https") or not parsed.hostname or parsed.username or parsed.password:
            return ""
        parsed.port  # reject malformed explicit ports
    except ValueError:
        return ""
    return value


def pilot_pair_guard(event: dict[str, Any], path: str, *, now: float | None = None) -> str:
    """Read a temporary exact-pair exclusion before any automatic triage.

    Removing the file restores the baseline. No conversation or policy row is
    created, and completed guarded claims are never replayed after restoration.
    """
    if not path:
        return ""
    try:
        with open(path, encoding="utf-8") as stream:
            raw = stream.read(4097)
    except FileNotFoundError:
        return ""
    if len(raw) > 4096:
        raise ValueError("pilot pair guard exceeds 4096 characters")
    rule = json.loads(raw)
    if not isinstance(rule, dict) or set(rule) != {
        "source", "account_ref", "peer_id", "purpose", "issued_at", "expires_at",
    }:
        raise ValueError("invalid pilot pair guard")
    issued, expires = rule["issued_at"], rule["expires_at"]
    if any(type(value) not in (int, float) or not math.isfinite(value)
           for value in (issued, expires)) or not 0 < expires - issued <= 86400:
        raise ValueError("pilot pair guard requires a finite expiry within 24 hours")
    if (rule["source"] != "telegram"
        or not isinstance(rule["account_ref"], str)
        or not re.fullmatch(r"telegram:[0-9]+", rule["account_ref"])
        or not isinstance(rule["peer_id"], str)
        or not re.fullmatch(r"[0-9]+", rule["peer_id"])
        or not isinstance(rule["purpose"], str) or not rule["purpose"].strip()
        or len(rule["purpose"]) > 128):
        raise ValueError("pilot pair guard requires exact Telegram identities and purpose")
    current = time.time() if now is None else now
    if not issued <= current < expires:
        return ""
    if all(event.get(key) == rule[key] for key in ("source", "account_ref", "peer_id")):
        return rule["purpose"]
    return ""


def _bounded_text(value: object, limit: int) -> str:
    return str(value or "").strip()[:limit]


def _single_line(value: object, limit: int) -> str:
    return " ".join(_bounded_text(value, limit).split())


_MAIL_SOURCES = frozenset({"gmail", "mail", "imap", "email"})
_EMAIL_ADDRESS = re.compile(r"[^@\s<>]+@[^@\s<>]+")
_MAILBOX_PREFIX = "Почтовый аккаунт: "


def _mailbox_identity(event: dict[str, Any]) -> str | None:
    source = _single_line(event.get("source"), 128).split(":", 1)[0].lower()
    if source not in _MAIL_SOURCES:
        return None
    body = str(event.get("body") or "")
    first_line = body.splitlines()[0].strip() if body else ""
    if first_line.startswith(_MAILBOX_PREFIX):
        address = first_line[len(_MAILBOX_PREFIX):].strip()
        if _EMAIL_ADDRESS.fullmatch(address):
            return address
    account_ref = _single_line(event.get("account_ref"), 256)
    if not account_ref:
        raise ValueError("mail event has neither an exact mailbox nor account_ref")
    return f"account_ref:{account_ref}"


def _notification(event: dict[str, Any], summary: str) -> str:
    mailbox = _mailbox_identity(event)
    if mailbox is None:
        return "✅ Глубокий разбор входящего сообщения готов.\n\n" + summary
    sender = _single_line(event.get("sender"), 320) or "отправитель неизвестен"
    return f"📩 Почта: {sender} → {mailbox}\n\n{summary}"


def _credential(name: str, filename: str = "userio.env") -> str:
    direct = os.environ.get(name, "").strip()
    if direct:
        return direct
    directory = os.environ.get("CREDENTIALS_DIRECTORY", "").strip()
    path = os.path.join(directory, filename) if directory else ""
    if not path or not os.path.isfile(path):
        raise RuntimeError(f"{name} is not configured")
    with open(path, encoding="utf-8") as stream:
        for raw in stream:
            key, separator, value = raw.strip().partition("=")
            if separator and key == name:
                return value.strip().strip('"').strip("'")
    raise RuntimeError(f"{name} is missing from the credential file")


def _noticeplace_base_url(event_url: str) -> str:
    value = event_url.strip().rstrip("/")
    suffix = "/v1/events"
    if not value.endswith(suffix):
        raise RuntimeError("USERIO_NOTICEPLACE_EVENT_URL must end with /v1/events")
    return value[:-len(suffix)]


class JsonHttpError(RuntimeError):
    def __init__(self, status: int, detail: str) -> None:
        super().__init__(f"HTTP {status}: {detail}")
        self.status = status
        self.detail = detail


class JsonHttp:
    def __init__(self, base_url: str, token: str | None = None, timeout: float = 15.0) -> None:
        self.base_url = base_url.rstrip("/")
        self.token = token
        self.timeout = timeout

    def request(
        self, method: str, path: str, payload: dict[str, Any] | None = None,
        *, headers: dict[str, str] | None = None,
    ) -> dict[str, Any]:
        data = None if payload is None else json.dumps(payload).encode("utf-8")
        request_headers = {"Accept": "application/json", **(headers or {})}
        if data is not None:
            request_headers["Content-Type"] = "application/json"
        if self.token:
            request_headers["Authorization"] = f"Bearer {self.token}"
        request = urllib.request.Request(
            self.base_url + path, data=data, method=method, headers=request_headers,
        )
        try:
            with urllib.request.urlopen(request, timeout=self.timeout) as response:
                body = response.read(1_000_001)
        except urllib.error.HTTPError as error:
            body = error.read(4096).decode("utf-8", "replace")
            raise JsonHttpError(error.code, _bounded_text(body, 1000)) from error
        if len(body) > 1_000_000:
            raise RuntimeError("JSON response exceeded limit")
        result = json.loads(body or b"{}")
        if not isinstance(result, dict):
            raise RuntimeError("JSON response must be an object")
        return result
