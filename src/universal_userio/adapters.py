"""Transport adapters; credentials and provider URLs stay outside the AI domain."""

from __future__ import annotations

import asyncio
import base64
import datetime as dt
from email.utils import parsedate_to_datetime
import json
import io
import math
import os
import re
import shlex
import socket
import subprocess
import threading
import time
from types import SimpleNamespace
import urllib.error
import urllib.parse
import urllib.request
import uuid
import hashlib
from email.message import EmailMessage
from email.utils import parseaddr
from pathlib import Path
from dataclasses import dataclass, replace
from typing import TYPE_CHECKING, Any, Mapping

from . import chatgpt_sessions
from .chatgpt_request_trace import CHATGPT_REQUEST_TRACE, classify_endpoint, retry_after_seconds
from .channels.core import AdapterNotSupported
_THINK_BLOCK = re.compile(r"<think>.*?</think>", re.DOTALL)
from .contracts import ChannelFile, ContactResolutionUnavailable, DeliveryNotSubmittedError, InboxMessage, ReplyDraft
from .telegram_history_refresh import TELEGRAM_HISTORY_REFRESH
from .rust_core_binding import CoreBindingError, evaluate_result, store_read_evaluator

if TYPE_CHECKING:
    from .service import UserIOService
    from .store import SQLiteUserIOStore


def inbox_message_from_envelope(payload: Mapping[str, Any], *, received_at: float) -> InboxMessage:
    if payload.get("schema") != "universal.inbox.message.v1":
        raise ValueError("unsupported inbox schema")
    source = str(payload.get("source") or "").strip().lower()
    message_id = str(payload.get("message_id") or "").strip()
    sender = str(payload.get("sender") or "").strip()
    body = str(payload.get("body") or "").strip()
    if (
        source not in {"telegram", "matrix", "whatsapp", "vk", "phone", "sms", "email", "gmail", "chatgpt", "max", "yandex", "dion"}
        and not source.startswith("gmail:")
        and not source.startswith("email:")
        and not source.startswith("matrix:")
        and not source.startswith("chatgpt:")
    ):
        raise ValueError("unsupported message source")
    if source in {"telegram", "max", "sms"}:
        body = str(payload.get("body") or "")
    if not message_id or not sender:
        raise ValueError("inbox message requires message_id and sender")
    if "received_at" in payload:
        timestamp = payload["received_at"]
        if type(timestamp) not in (int, float) or not math.isfinite(timestamp) or timestamp <= 0:
            raise ValueError("received_at must be a positive finite unix timestamp")
        received_at = float(timestamp)
    provider_read = payload.get("provider_read")
    if provider_read is not None and type(provider_read) is not bool:
        raise ValueError("provider_read must be a boolean or null")
    sender_name = str(payload.get("sender_name") or "").strip()
    direction = str(payload.get("direction") or "incoming").strip().lower()
    if direction not in {"incoming", "outgoing", "system"}:
        raise ValueError("unsupported message direction")
    conversation_kind = str(payload.get("conversation_kind") or "").strip().lower()
    if conversation_kind and conversation_kind not in {"direct", "group", "channel", "unknown", "telegram_bot"}:
        raise ValueError("unsupported conversation_kind")
    peer_id = str(payload.get("peer_id") or "").strip()
    if len(peer_id) > 128:
        raise ValueError("peer_id must be at most 128 characters")
    reconciliation = payload.get("reconciliation", False)
    if type(reconciliation) is not bool:
        raise ValueError("reconciliation must be a boolean")
    sender_is_bot = payload.get("sender_is_bot", False)
    if type(sender_is_bot) is not bool:
        raise ValueError("sender_is_bot must be a boolean")
    edited_at = payload.get("edited_at", 0.0)
    if edited_at in (None, ""):
        edited_at = 0.0
    if type(edited_at) not in (int, float) or type(edited_at) is bool:
        raise ValueError("edited_at must be a unix timestamp number")
    edited_at = float(edited_at)
    if not math.isfinite(edited_at) or edited_at < 0:
        raise ValueError("edited_at must not be negative")
    raw_attachments = payload.get("attachments")
    parsed_attachments: list[dict[str, Any]] = []
    if isinstance(raw_attachments, list):
        for idx, item in enumerate(raw_attachments):
            if not isinstance(item, Mapping):
                continue
            att = {"idx": idx}
            for key in (
                "kind", "content_type", "filename", "src", "attachment_id", "provider_ref",
                "transcript", "transcription_status", "transcription_model", "provider_media_id",
            ):
                if key in item and item[key] is not None:
                    att[key] = item[key]
            if "size" in item and item["size"] is not None:
                try:
                    att["size"] = int(item["size"])
                except (TypeError, ValueError):
                    pass
            parsed_attachments.append(att)

    # Audio transcription is an ingress enrichment, not an agent tool.  The
    # provider adapter preserves the original media attachment and puts the STT
    # result beside it.  Promote that text into the canonical message body so
    # every consumer (UI, MCP, agents, search) sees speech as normal text.
    transcripts = [
        str(att.get("transcript") or "").strip()
        for att in parsed_attachments
        if str(att.get("kind") or "").lower() in {"audio", "voice"}
        and str(att.get("transcript") or "").strip()
    ]
    if transcripts:
        transcript = "\n\n".join(dict.fromkeys(transcripts))
        placeholder = bool(re.fullmatch(
            r"\[\s*(?:(?:Telegram|WhatsApp)\s+)?(?:audio|voice|аудио|голосовое)\s*\]",
            body, flags=re.IGNORECASE,
        ))
        if not body or placeholder:
            body = transcript[:65_536]
        elif transcript.startswith(body):
            # Telegram ingress historically caps the visible body at 8k. If it
            # already contains the beginning of a long transcript, replace the
            # prefix with the canonical transcript instead of duplicating it.
            body = transcript[:65_536]
        elif "\n\n" in body and transcript.startswith(body.split("\n\n", 1)[1]):
            caption = body.split("\n\n", 1)[0]
            body = (caption + "\n\n[Транскрипция]\n" + transcript)[:65_536]
        elif transcript not in body:
            body = (body + "\n\n[Транскрипция]\n" + transcript)[:65_536]

    return InboxMessage(
        source, message_id, sender, body, received_at,
        sender_name=sender_name,
        peer_profile={k: str(v)[:256] for k, v in payload.get("peer_profile", {}).items() if k in {"username", "first_name", "last_name", "phone"}} if isinstance(payload.get("peer_profile"), dict) else None,
        attachments=tuple(parsed_attachments),
        direction=direction,
        conversation_kind=conversation_kind,
        peer_id=peer_id,
        reconciliation=reconciliation,
        sender_is_bot=sender_is_bot,
        edited_at=edited_at,
        provider_read=provider_read,
        conversation_title=str(payload.get("conversation_title") or "")[:256],
        outbox_receipt=str(payload.get("outbox_receipt") or "")[:256],
        provider_reply_to=str(payload.get('provider_reply_to') or '')[:128],
        provider_thread_id=str(payload.get('provider_thread_id') or '')[:128],
    )


class DirectProviderOutbox:
    """Production fallback: only provider-owned transports may deliver human replies.

    ChatGPT is a direct provider sidecar; unsupported providers fail closed instead
    of routing ordinary conversation traffic through NoticePlace.
    """
    def send_reply(self, *, route_id: str, conversation_id: str, draft_id: str, body: str) -> str:
        raise RuntimeError(f"no direct provider outbox for route {route_id!r}")

    def send_chatgpt_reply(self, *, chat_ref: str, draft_id: str, body: str) -> str:
        result = _configured_chatgpt_cdp_client().call("send_message", {
            "chatRef": chat_ref, "text": body, "confirmation": "SEND_MESSAGE", "idempotencyKey": draft_id,
        })
        message_ref = result.get("messageRef")
        if not isinstance(message_ref, str) or not message_ref:
            raise RuntimeError("chatgpt-cdp-mcp returned no sent-message receipt")
        return message_ref


class ByokBridgeGenerator:
    """Draft generator that runs a user's own endpoint through the byok-bridge.

    The bridge wraps @bezrabotnyi/byok (SSRF-safe: HTTPS-only, public IPs),
    so UserIO never calls arbitrary user URLs itself.
    """

    def __init__(self, *, bridge_url: str, bridge_token: str, endpoint: str, model: str, api_key: str,
                 runner: Any = urllib.request.urlopen, timeout: int = 90) -> None:
        self._bridge_url, self._bridge_token = bridge_url.rstrip("/"), bridge_token
        self._endpoint, self._model, self._api_key = endpoint, model, api_key
        self._runner, self._timeout = runner, timeout

    def suggest_with_context(self, *, conversation_id: str, latest_message: InboxMessage,
                             history: Sequence[dict[str, object]], limit: int,
                             actor_context: dict[str, str] | None = None) -> list[str]:
        from .ai import OpenAICompatibleDraftGenerator

        def text_only_hints(attachments):
            # The maintained /chat bridge accepts a text prompt, not images.
            # Preserve attachment kind without claiming it received pixels.
            return [dict(hint, image_available=False)
                    for hint in OpenAICompatibleDraftGenerator._attachment_hints(attachments)]

        current = replace(latest_message, attachments=tuple(text_only_hints(latest_message.attachments)))
        context = [dict(entry, attachments=text_only_hints(entry.get("attachments"))) for entry in history[-20:]]
        prompt = (OpenAICompatibleDraftGenerator._draft_instruction()
                  + " Return only the proposed reply text.\n"
                  + OpenAICompatibleDraftGenerator._reply_prompt(
                      conversation_id=conversation_id, latest_message=current,
                      history=context, actor_context=actor_context))
        drafts: list[str] = []
        for _ in range(max(1, limit)):
            text = self._chat(prompt)
            if text and text not in drafts:
                drafts.append(text)
            if len(drafts) >= limit:
                break
        return drafts

    def suggest_with_actor_context(self, *, actor_context: dict[str, str], **kwargs) -> list[str]:
        return self.suggest_with_context(actor_context=actor_context, **kwargs)

    def _chat(self, prompt: str) -> str:
        payload = {
            "base_url": self._endpoint, "api_key": self._api_key, "model_id": self._model,
            "prompt": prompt, "max_output_tokens": 2000,
        }
        request = urllib.request.Request(  # noqa: S310
            self._bridge_url + "/chat",
            data=json.dumps(payload, ensure_ascii=False).encode(),
            headers={"Content-Type": "application/json", "Authorization": f"Bearer {self._bridge_token}"},
            method="POST",
        )
        try:
            with self._runner(request, timeout=self._timeout) as response:
                if int(response.status) != 200:
                    raise RuntimeError(f"BYOK bridge returned HTTP {response.status}")
                data = json.loads(response.read())
        except urllib.error.HTTPError as error:
            detail = error.read().decode(errors="replace")[:200]
            raise RuntimeError(f"BYOK bridge returned HTTP {error.code}: {detail}") from error
        except (OSError, urllib.error.URLError) as error:
            raise RuntimeError("BYOK bridge is unreachable") from error
        return _THINK_BLOCK.sub("", str(data.get("text", ""))).strip()


class TelegramConnectorRefused(DeliveryNotSubmittedError):
    """The connector answered an approved send before any provider call.

    Nothing reached Telegram, so the durable claim can be released without any
    risk of a duplicate message. ``connector_code`` is the machine-readable
    reason the owner has to act on.
    """

    def __init__(self, message: str, *, connector_code: str = "", http_status: int = 0) -> None:
        self.connector_code, self.http_status = connector_code, http_status
        super().__init__(message)


# HTTP answers the telegram-qr connector produces before it touches Telegram:
# it refuses a request outright, so delivery is proven impossible. Anything
# else (5xx, 408, 429, socket errors) may arrive with the message already on
# the wire and must stay an uncertain outcome.
_CONNECTOR_REFUSED_HTTP = frozenset({400, 401, 403, 404, 405, 409, 410, 415, 422})


def _connector_code(detail: str) -> str:
    try:
        return str(json.loads(detail or "{}").get("code") or "")
    except (TypeError, ValueError):
        return ""


def _connector_unreachable_message() -> str:
    return ("Коннектор Telegram недоступен: соединение не установлено, "
            "сообщение не отправлено, черновик можно отправить снова.")


def _default_connector_probe(base_url: str, timeout: int) -> None:
    """Open and immediately close a TCP connection to the connector.

    The probe never carries the approved message. It exists only to prove
    that the connector was not accepting connections, which is the single
    transport fact that proves a request was never submitted.
    """
    parts = urllib.parse.urlsplit(base_url)
    host = parts.hostname
    if not host:
        raise ValueError("Telegram connector URL has no host")
    port = parts.port or (443 if parts.scheme == "https" else 80)
    with socket.create_connection((host, port), timeout=timeout):
        return


def _connector_refusal_message(status: int, detail: str) -> str:
    """Owner-facing text for a refusal that happened before provider IO."""
    code = _connector_code(detail)
    if code == "account_relogin_required":
        return ("Telegram отозвал вход этого аккаунта. Переподключите его в UserIO — "
                "сообщение не отправлено, черновик можно отправить снова.")
    if code == "account_not_connected":
        return ("Аккаунт Telegram сейчас не подключён. Сообщение не отправлено, "
                "черновик можно отправить снова после подключения.")
    if code == "chat_not_known":
        return ("Аккаунт Telegram не видит этот чат. Сообщение не отправлено, "
                "черновик можно отправить снова.")
    return f"Telegram не принял сообщение до отправки (HTTP {status}). Черновик можно отправить снова."


class TelegramQrHttpError(RuntimeError):
    """Sanitized connector HTTP failure with retry metadata and no body text."""

    def __init__(self, status: int, retry_after_seconds: float | None = None) -> None:
        super().__init__(f"telegram-qr connector returned HTTP {int(status)}")
        self.code = int(status)
        self.retry_after_seconds = retry_after_seconds


def _telegram_retry_after(headers: Any) -> float | None:
    if headers is None:
        return None
    value = headers.get("Retry-After")
    try:
        return max(0.0, float(value))
    except (TypeError, ValueError):
        try:
            retry_at = parsedate_to_datetime(str(value))
            if retry_at.tzinfo is None:
                retry_at = retry_at.replace(tzinfo=dt.timezone.utc)
            return max(0.0, (retry_at - dt.datetime.now(dt.timezone.utc)).total_seconds())
        except (TypeError, ValueError, OverflowError):
            return None


class TelegramQrHttpOutbox:
    reaction_remove_supported = True
    """Deliver approved Telegram drafts through the telegram-qr connector.

    The connector owns every Telegram session (login, live ingest, delivery),
    so auth keys are never shared between processes. ``send_reply`` posts the
    chat label and body to its ``POST /send`` endpoint.
    """

    def __init__(self, base_url: str, token: str, *, runner: Any = urllib.request.urlopen,
                 timeout: int = 20, probe: Any = None, status_ttl: float = 30.0,
                 status_timeout: float = 3.0, native_source_reply_sender=None,
                 native_reconcile=None) -> None:
        self._native_source_reply_sender = native_source_reply_sender
        self._native_reconcile = native_reconcile
        self._base_url, self._token, self._runner, self._timeout = base_url.rstrip("/"), token, runner, timeout
        self._probe = probe or _default_connector_probe
        self._status_ttl = status_ttl
        # Capabilities are read on every messenger operation, so the
        # availability probe must answer fast even when the connector is
        # unreachable.
        self._status_timeout = max(0.5, min(float(status_timeout), float(timeout)))
        self._resolution_status: dict[str, tuple[float, dict[str, object]]] = {}

    def contact_resolution_status(self, account_ref: str) -> dict[str, object]:
        """Report whether this account can resolve a new peer right now.

        Turning a username into a peer id needs the connector's own live
        Telegram session, so it can be impossible while the account itself
        looks healthy. The verdict is cached briefly, because capabilities
        are read on every messenger operation.

        The answer is one of:

        ``resolvable`` True  - the connector holds a live session for the account.
        ``resolvable`` False - it does not; ``reason`` says why.
        ``resolvable`` None  - the connector's own state could not be read;
                               ``reason`` says why.
        """
        account = str(account_ref or "")
        cached = self._resolution_status.get(account)
        now = time.monotonic()
        if cached is not None and now - cached[0] < self._status_ttl:
            return dict(cached[1])
        status = self._read_contact_resolution_status(account)
        self._resolution_status[account] = (now, status)
        return dict(status)

    def _read_contact_resolution_status(self, account_ref: str) -> dict[str, object]:
        # Transport first: a refused connection proves the connector is down,
        # which is exactly what makes a first contact impossible.
        try:
            self._probe(self._base_url, self._status_timeout)
        except (ConnectionRefusedError, socket.gaierror):
            return {"resolvable": False, "reason": "connector_unreachable"}
        except (OSError, urllib.error.URLError):
            return {"resolvable": None, "reason": "connector_status_unavailable"}
        request = urllib.request.Request(  # noqa: S310
            f"{self._base_url}/state", headers={"Authorization": f"Bearer {self._token}"})
        try:
            with self._runner(request, timeout=self._status_timeout) as response:
                rows = json.loads(response.read().decode() or "[]")
        except urllib.error.HTTPError:
            return {"resolvable": None, "reason": "connector_status_unavailable"}
        except (OSError, urllib.error.URLError):
            return {"resolvable": False, "reason": "connector_unreachable"}
        except (TypeError, ValueError):
            return {"resolvable": None, "reason": "connector_status_unavailable"}
        if not isinstance(rows, list):
            return {"resolvable": None, "reason": "connector_status_unavailable"}
        for row in rows:
            if not isinstance(row, dict) or str(row.get("accountId") or "") != account_ref:
                continue
            connected = str(row.get("status") or "").startswith("connected")
            return {"resolvable": bool(connected),
                    "reason": "" if connected else "account_not_connected"}
        return {"resolvable": False, "reason": "account_not_connected"}

    def _assert_connector_accepts(self) -> None:
        """Refuse to send when the connector is provably not accepting connections.

        The check runs in the connection phase, before a single request byte
        exists. A refused connection or a failed name resolution proves the
        connector accepted nothing, so the durable claim may be released and
        the exact retry stays possible.

        Every other outcome stays uncertain and the request continues: the
        connector may have accepted an earlier attempt and died before it
        answered, so a request-phase failure must never release a claim.
        """
        try:
            self._probe(self._base_url, self._timeout)
        except (ConnectionRefusedError, socket.gaierror) as error:
            raise DeliveryNotSubmittedError(_connector_unreachable_message()) from error
        except (OSError, urllib.error.URLError):
            return

    def _telegram_admin_call(self, endpoint: str, payload: dict[str, object]) -> dict[str, object]:
        request=urllib.request.Request(f"{self._base_url}/{endpoint.lstrip('/')}",data=json.dumps(payload).encode(),method="POST",
            headers={"Content-Type":"application/json","Authorization":f"Bearer {self._token}"})
        try:
            with self._runner(request,timeout=self._timeout) as response:
                result=json.loads(response.read().decode() or "{}")
        except urllib.error.HTTPError as error:
            detail=error.read().decode(errors="replace")[:200]
            if error.code in _CONNECTOR_REFUSED_HTTP:
                raise TelegramConnectorRefused(_connector_refusal_message(error.code,detail),
                    connector_code=_connector_code(detail),http_status=error.code) from error
            raise RuntimeError("Telegram admin outcome may be unknown") from error
        except (OSError,urllib.error.URLError) as error:
            raise RuntimeError("Telegram admin outcome may be unknown: connector is unreachable") from error
        if not isinstance(result,dict): raise RuntimeError("Telegram admin response is invalid")
        return result

    def _button_call(self, endpoint: str, payload: dict[str, object]) -> dict[str, object]:
        request=urllib.request.Request(f"{self._base_url}/{endpoint.lstrip('/')}",
            data=json.dumps(payload).encode(),method='POST',
            headers={'Content-Type':'application/json','Authorization':f'Bearer {self._token}'})
        try:
            with self._runner(request,timeout=self._timeout) as response:
                result=json.loads(response.read().decode() or '{}')
        except urllib.error.HTTPError as error:
            try: body=json.loads(error.read().decode(errors='replace'))
            except (TypeError,ValueError): body={}
            if isinstance(body,dict) and body.get('submitted') is False:
                raise DeliveryNotSubmittedError('Telegram button refused before submission') from error
            raise RuntimeError('Telegram button outcome may be unknown') from error
        except (OSError,urllib.error.URLError) as error:
            raise RuntimeError('Telegram button outcome may be unknown: connector is unreachable') from error
        if not isinstance(result,dict): raise RuntimeError('Telegram button response is invalid')
        return result

    def prepare_button_click(self, *, account_ref: str, peer_id: str, message_id: str,
                             row: int, column: int, button_text: str) -> dict[str, object]:
        result=self._button_call('/button/prepare',{'account_id':account_ref,'peer_id':peer_id,
            'message_id':message_id,'row':row,'column':column,'button_text':button_text})
        if (result.get('ok') is not True or result.get('account_id')!=account_ref
                or str(result.get('peer_id'))!=peer_id or str(result.get('message_id'))!=message_id
                or result.get('button_text')!=button_text or not result.get('callback_data_base64')):
            raise DeliveryNotSubmittedError('Telegram button preflight refused')
        return result

    def button_click(self, *, account_ref: str, peer_id: str, message_id: str, row: int,
                     column: int, button_text: str, callback_data_base64: str,
                     request_id: str) -> dict[str, object]:
        result=self._button_call('/button',{'account_id':account_ref,'peer_id':peer_id,
            'message_id':message_id,'row':row,'column':column,'button_text':button_text,
            'callback_data_base64':callback_data_base64,'request_id':request_id})
        if (result.get('ok') is not True or result.get('account_id')!=account_ref
                or str(result.get('peer_id'))!=peer_id or str(result.get('message_id'))!=message_id
                or result.get('button_text')!=button_text or result.get('row')!=row
                or result.get('column')!=column or result.get('status')!='accepted'
                or not result.get('provider_receipt')):
            raise RuntimeError('Telegram button provider receipt identity conflict')
        return result

    def telegram_admin_prepare(self, *, account_ref: str, operation: str,
                               payload: dict[str, object]) -> dict[str, object]:
        result=self._telegram_admin_call("/admin/prepare",{"account_id":account_ref,
            "operation":operation,"payload":payload})
        if result.get("ok") is not True: raise TelegramConnectorRefused("Telegram admin preflight refused")
        return result

    def telegram_admin_execute(self, *, account_ref: str, operation: str, payload: dict[str, object],
                               request_id: str) -> dict[str, object]:
        result=self._telegram_admin_call("/admin/execute",{"account_id":account_ref,
            "operation":operation,"payload":payload,"request_id":request_id})
        if result.get("ok") is not True or result.get("account_id")!=account_ref:
            raise RuntimeError("Telegram admin receipt identity conflict")
        return result

    def telegram_admin_status(self, *, account_ref: str, request_id: str) -> dict[str, object]:
        result=self._telegram_admin_call("/admin/status",{"account_id":account_ref,"request_id":request_id})
        if result.get("ok") is not True or result.get("account_id")!=account_ref:
            raise RuntimeError("Telegram admin status identity conflict")
        return result

    def send_reply(self, *, chat: str, body: str, draft_id: str, chat_id: str = "", account_ref: str = "",
                   slot: str = "", reply_to: Mapping[str, object] | None = None) -> str:
        if not body or (reply_to is None and not chat):
            raise ValueError("Telegram delivery requires chat and body")
        if reply_to is not None:
            # A source-bound reply answers one exact message: the source id
            # and the text that source carried when it was picked are both
            # required, so the answer can never land under another message.
            if (not isinstance(reply_to, Mapping)
                    or set(reply_to) - {"message_id", "expected_text", "thread_id"}):
                raise ValueError("Telegram reply_to must be a source-bound reply object")
            message_id = reply_to.get("message_id")
            expected_text = reply_to.get("expected_text")
            thread_id = reply_to.get("thread_id", "")
            if (not isinstance(message_id, str) or not isinstance(expected_text, str)
                    or not isinstance(thread_id, str)):
                raise ValueError("Telegram reply_to requires source message id and exact source text")
            receipt = self.reply_message(
                chat_id=chat_id, account_ref=account_ref, message_id=message_id,
                thread_id=thread_id, expected_text=expected_text, text=body, request_id=draft_id,
            )
            # The durable receipt names the source the answer is bound to, so
            # the binding survives in UserIO and not only in the connector.
            return (f"telegram-qr:{slot or '?'}:{receipt['message_id']}:{draft_id}"
                    f":reply_to:{receipt['reply_to_id']}:thread:{receipt['thread_id']}")
        # The attempt id binds this exact approval to the provider receipt the
        # connector records, so an uncertain outcome can be resolved later
        # without ever replaying the message.
        payload = json.dumps({"chat": chat, "chat_id": chat_id, "account_id": account_ref,
                              "slot": slot, "body": body, "attempt_id": draft_id}).encode()
        request = urllib.request.Request(  # noqa: S310
            f"{self._base_url}/send", data=payload, method="POST",
            headers={"Content-Type": "application/json", "Authorization": f"Bearer {self._token}"},
        )
        self._assert_connector_accepts()
        try:
            with self._runner(request, timeout=self._timeout) as response:
                data = json.loads(response.read().decode() or "{}")
        except urllib.error.HTTPError as error:
            detail = error.read().decode()[:200]
            if error.code in _CONNECTOR_REFUSED_HTTP:
                raise TelegramConnectorRefused(
                    _connector_refusal_message(error.code, detail), connector_code=_connector_code(detail),
                    http_status=error.code,
                ) from error
            raise RuntimeError(f"telegram-qr delivery failed: HTTP {error.code} {detail}") from error
        except (OSError, urllib.error.URLError) as error:
            raise RuntimeError("telegram-qr connector is unreachable") from error
        return f"telegram-qr:{data.get('slot', '?')}:{data.get('message_id', 'sent')}:{draft_id}"

    def reconcile_history(self, *, account_ref: str, peer_id: str, limit: int = 200,
                          before_id: int = 0) -> dict[str, object]:
        """Read the provider's authoritative history for one peer.

        The connector fetches the peer's history from Telegram and mirrors it
        into UserIO. It never sends anything and never acknowledges a read.
        """
        if not account_ref or not re.fullmatch(r"-?[1-9][0-9]*", peer_id):
            raise ValueError("Telegram history reconciliation requires an exact account and peer")
        if type(before_id) is not int or not 0 <= before_id <= 2147483647:
            raise ValueError('Telegram history cursor is invalid')
        page_limit = max(1, min(200, int(limit)))
        if self._native_reconcile is not None:
            try:
                native = self._native_reconcile(self._base_url, self._token, account_ref,
                                                peer_id, page_limit, before_id)
            except Exception:
                raise RuntimeError("telegram-qr native reconciliation unavailable") from None
            if (not isinstance(native, dict) or type(native.get("status")) is not int):
                raise RuntimeError("telegram-qr native reconciliation answer invalid")
            status = native["status"]
            if not 200 <= status < 300:
                retry_after = (_telegram_retry_after({"Retry-After": native.get("retry_after")})
                               if status == 429 else None)
                raise TelegramQrHttpError(status, retry_after)
            result = native.get("body")
        else:
            payload = json.dumps({"account_id": account_ref, "peer_id": peer_id,
                                  "limit": page_limit, "before_id": before_id}).encode()
            request = urllib.request.Request(  # noqa: S310
                f"{self._base_url}/reconcile", data=payload, method="POST",
                headers={"Content-Type": "application/json", "Authorization": f"Bearer {self._token}"},
            )
            try:
                with self._runner(request, timeout=20) as response:
                    result = json.loads(response.read().decode() or "{}")
            except urllib.error.HTTPError as error:
                retry_after = _telegram_retry_after(error.headers) if error.code == 429 else None
                raise TelegramQrHttpError(error.code, retry_after) from error
            except (OSError, urllib.error.URLError) as error:
                raise RuntimeError("telegram-qr connector is unreachable") from error
        if (not isinstance(result, dict) or str(result.get("account_id") or "") != account_ref
                or str(result.get('peer_id') or '') != peer_id):
            raise RuntimeError("telegram-qr history reconciliation identity mismatch")
        return result

    def send_attempt(self, attempt_id: str) -> dict[str, object]:
        """Read the connector's durable record of one approved send attempt.

        The connector records every attempt before it touches Telegram, so its
        answer binds this exact approval to a provider message id, to a refusal
        that happened before provider IO, or to the honest "still unknown"
        state. Nothing here can send a message.
        """
        if not attempt_id:
            raise ValueError("Telegram send attempt requires an attempt id")
        request = urllib.request.Request(  # noqa: S310
            f"{self._base_url}/send-attempt",
            data=json.dumps({"attempt_id": attempt_id}).encode(), method="POST",
            headers={"Content-Type": "application/json", "Authorization": f"Bearer {self._token}"},
        )
        try:
            with self._runner(request, timeout=self._timeout) as response:
                result = json.loads(response.read().decode() or "{}")
        except urllib.error.HTTPError as error:
            if error.code == 404:
                return {"state": "absent"}
            retry_after = _telegram_retry_after(error.headers) if error.code == 429 else None
            raise TelegramQrHttpError(error.code, retry_after) from error
        except (OSError, urllib.error.URLError) as error:
            raise RuntimeError("telegram-qr connector is unreachable") from error
        if not isinstance(result, dict) or not isinstance(result.get("state"), str):
            raise RuntimeError("telegram-qr send attempt answer is invalid")
        return result

    def resolve_contact(self, identifier: str, *, account_ref: str) -> dict[str, object]:
        """Resolve a Telegram username or phone number into a native peer.

        The connector owns the Telegram session, so only it can turn a
        username into the peer id the approved send addresses. Nothing is
        written to Telegram here.
        """
        value = str(identifier or "").strip().lstrip("@")
        if not account_ref or not value or len(value) > 64:
            raise ValueError("Telegram contact resolution requires an account and an identifier")
        payload = json.dumps({"account_id": account_ref, "identifier": value}).encode()
        request = urllib.request.Request(
            f"{self._base_url}/resolve", data=payload, method="POST",
            headers={"Content-Type": "application/json", "Authorization": f"Bearer {self._token}"},
        )
        try:
            with self._runner(request, timeout=self._timeout) as response:
                result = json.loads(response.read().decode() or "{}")
        except urllib.error.HTTPError as error:
            detail = error.read().decode(errors="replace")[:200]
            if error.code in _CONNECTOR_REFUSED_HTTP:
                raise TelegramConnectorRefused(
                    _connector_refusal_message(error.code, detail),
                    connector_code=_connector_code(detail), http_status=error.code,
                ) from error
            raise ValueError(f"telegram-qr contact resolution failed: HTTP {error.code}") from error
        except (OSError, urllib.error.URLError) as error:
            # Nothing was sent and nothing was resolved. The connector was
            # not reachable, so the reason is named instead of leaking a
            # transport string into the consumer's answer.
            raise ContactResolutionUnavailable("connector_unreachable") from error
        except (TypeError, ValueError) as error:
            raise ContactResolutionUnavailable(
                "connector_answer_invalid",
                message=f"telegram-qr contact resolution answered invalidly: {error}",
            ) from None
        if not isinstance(result, dict) or result.get("ok") is not True:
            raise ValueError(str(result.get("error") or "telegram-qr contact resolution failed"))
        peer_id = str(result.get("peer_id") or "")
        if not peer_id.lstrip("-").isdigit():
            raise ValueError("telegram-qr contact resolution returned no peer")
        return {
            "peer_id": peer_id,
            "name": str(result.get("name") or ""),
            "username": str(result.get("username") or ""),
            "phone": str(result.get("phone") or ""),
        }

    def reply_message(self, *, chat_id: str, account_ref: str, message_id: str,
                      thread_id: str, expected_text: str, text: str, request_id: str,
                      format: str | None = None) -> dict[str, object]:
        if (not re.fullmatch(r"telegram:[1-9][0-9]*", account_ref)
                or not re.fullmatch(r"-?[1-9][0-9]*", chat_id)
                or not message_id.isdigit() or not 0 < int(message_id) <= 0x7FFFFFFF
                or thread_id and (not thread_id.isdigit() or not 0 < int(thread_id) <= 0x7FFFFFFF)
                or not isinstance(expected_text, str) or not isinstance(text, str)
                or not text.strip() or len(text) > 4096 or not request_id
                or format not in (None, 'telegram_markdown')):
            raise ValueError("Telegram reply requires exact account, chat, source, and bounded text")
        self._assert_connector_accepts()
        if self._native_source_reply_sender is not None:
            try:
                native = self._native_source_reply_sender(
                    self._base_url, self._token, self._timeout, account_ref, chat_id,
                    message_id, thread_id, expected_text, text, request_id, format)
            except Exception:
                raise RuntimeError("telegram-qr reply outcome is unknown: native transport") from None
            if (not isinstance(native, dict) or type(native.get("status")) is not int
                    or not isinstance(native.get("body"), dict)):
                raise RuntimeError("telegram-qr reply outcome is unknown: native response")
            status, result = native["status"], native["body"]
            if not 200 <= status < 300:
                submitted = result.get("submitted")
                if (status in _CONNECTOR_REFUSED_HTTP
                        and (submitted is False or submitted is None)
                        and result.get("code") != "send_outcome_unknown"):
                    detail = json.dumps(result)
                    raise TelegramConnectorRefused(
                        _connector_refusal_message(status, detail),
                        connector_code=_connector_code(detail), http_status=status)
                raise RuntimeError(f"telegram-qr reply outcome is unknown: HTTP {status}")
        else:
            payload = json.dumps({"account_id": account_ref, "chat_id": chat_id,
                                  "reply_to_id": message_id, "thread_id": thread_id,
                                  "expected_text": expected_text, "body": text,
                                  "request_id": request_id, **({'format': format} if format else {})}).encode()
            request = urllib.request.Request(
                f"{self._base_url}/send", data=payload, method="POST",
                headers={"Content-Type": "application/json", "Authorization": f"Bearer {self._token}"},
            )
            try:
                with self._runner(request, timeout=self._timeout) as response:
                    result = json.loads(response.read().decode() or "{}")
            except urllib.error.HTTPError as error:
                detail = error.read().decode(errors="replace")[:200]
                if error.code in _CONNECTOR_REFUSED_HTTP:
                    raise TelegramConnectorRefused(
                        _connector_refusal_message(error.code, detail),
                        connector_code=_connector_code(detail), http_status=error.code,
                    ) from error
                raise RuntimeError(f"telegram-qr reply outcome is unknown: HTTP {error.code}") from error
            except (OSError, urllib.error.URLError) as error:
                raise RuntimeError("telegram-qr reply outcome is unknown: connector is unreachable") from error
        # A repeated approval answers from the connector journal. That
        # receipt carries no body, so only the body check is relaxed: every
        # binding (account, peer, source, topic) is still verified.
        duplicate = result.get("duplicate") is True
        if (result.get("ok") is not True or result.get("account_id") != account_ref
                or str(result.get("peer_id")) != chat_id
                or not isinstance(result.get("message_id"), str)
                or not re.fullmatch(r"[1-9][0-9]*", result["message_id"])
                or int(result["message_id"]) > 0x7FFFFFFF
                or str(result.get("reply_to_id")) != message_id
                or str(result.get("thread_id") or "") != thread_id
                or (not duplicate and (result.get("out") is not True or
                    (result.get('input_text') != text or result.get('formatting_verified') is not True
                     if format else result.get('text') != text)))
                or type(result.get("date")) not in (int, float) or result["date"] <= 0):
            raise RuntimeError("Telegram reply receipt could not be verified")
        return result

    def upload_capabilities(self, *, account_ref: str) -> dict[str,int]:
        if not re.fullmatch(r"telegram:[1-9][0-9]*", account_ref):
            raise ValueError("Telegram upload limit requires an exact account")
        request=urllib.request.Request(
            f"{self._base_url}/upload-limit?account_id={urllib.parse.quote(account_ref)}",
            headers={"Authorization":f"Bearer {self._token}"})
        try:
            with self._runner(request,timeout=self._timeout) as response:
                result=json.loads(response.read().decode() or "{}")
        except (OSError,urllib.error.URLError) as error:
            raise RuntimeError("Telegram upload capability is unavailable") from error
        if (not isinstance(result,dict) or result.get("account_id")!=account_ref
                or type(result.get("max_bytes")) is not int or result["max_bytes"]<1
                or type(result.get("caption_max_bytes")) is not int or result["caption_max_bytes"]<1):
            raise RuntimeError("Telegram upload capability receipt is invalid")
        return {"max_bytes":result["max_bytes"],"caption_max_bytes":result["caption_max_bytes"]}

    def upload_limit(self, *, account_ref: str) -> int:
        return self.upload_capabilities(account_ref=account_ref)["max_bytes"]

    def send_file(self, *, account_ref: str, chat_id: str, filename: str, mime_type: str,
                  caption: str, data: bytes, sha256: str, request_id: str,
                  force_document: bool = False) -> dict[str, object]:
        if (not re.fullmatch(r"telegram:[1-9][0-9]*",account_ref)
                or not re.fullmatch(r"-?[1-9][0-9]*",chat_id)
                or not isinstance(data,bytes) or not data
                or type(force_document) is not bool
                or hashlib.sha256(data).hexdigest()!=sha256):
            raise ValueError("Telegram file scope or digest is invalid")
        try:
            limits=self.upload_capabilities(account_ref=account_ref)
        except Exception as error:
            raise DeliveryNotSubmittedError("Telegram upload preflight is unavailable") from error
        if len(data)>limits["max_bytes"] or len(caption.encode("utf-8"))>limits["caption_max_bytes"]:
            raise TelegramConnectorRefused("Telegram account upload limit refused the file before submission",
                connector_code="file_upload_limit",http_status=413)
        metadata={"account_id":account_ref,"peer_id":chat_id,"attempt_id":request_id,
            "filename":filename,"mime_type":mime_type,"caption":caption,
            "size":len(data),"sha256":sha256,"force_document":force_document}
        encoded=base64.urlsafe_b64encode(json.dumps(metadata,ensure_ascii=False,
            separators=(",",":")).encode()).decode().rstrip("=")
        request=urllib.request.Request(f"{self._base_url}/send-file",data=data,method="POST",
            headers={"Content-Type":"application/octet-stream","Authorization":f"Bearer {self._token}",
                "Content-Length":str(len(data)),"X-UserIO-File-Metadata":encoded})
        self._assert_connector_accepts()
        try:
            with self._runner(request,timeout=max(self._timeout,900)) as response:
                result=json.loads(response.read().decode() or "{}")
        except urllib.error.HTTPError as error:
            detail=error.read().decode(errors="replace")[:200]
            try: refused=json.loads(detail).get("submitted") is False
            except (ValueError,AttributeError): refused=False
            if refused or error.code in _CONNECTOR_REFUSED_HTTP:
                raise TelegramConnectorRefused("Telegram file upload was refused before submission",
                    connector_code="file_upload_refused",http_status=error.code) from error
            raise RuntimeError("Telegram file upload outcome is unknown") from error
        except (OSError,urllib.error.URLError) as error:
            raise RuntimeError("Telegram file upload outcome is unknown") from error
        return result

    def acknowledge(self, *, account_ref: str, chat_id: str, message_id: str) -> dict[str, object]:
        if not account_ref or not chat_id or not message_id.isdigit(): raise ValueError('exact account/peer/read cursor required')
        request = urllib.request.Request(f'{self._base_url}/read',data=json.dumps({'account_id':account_ref,'peer_id':chat_id,'max_id':int(message_id)}).encode(),method='POST',headers={'Content-Type':'application/json','Authorization':f'Bearer {self._token}'})
        with self._runner(request,timeout=self._timeout) as response:
            result = json.loads(response.read())
        if result.get('account_id') != account_ref or str(result.get('peer_id')) != chat_id or result.get('max_id') != int(message_id) or not result.get('ok'):
            raise RuntimeError('read receipt identity mismatch')
        return result

    def react(self, *, chat: str, chat_id: str, account_ref: str, message_id: str, emoji: str) -> dict[str, object]:
        if not (chat or chat_id) or not message_id or not isinstance(emoji, str):
            raise ValueError("Telegram reaction requires chat or chat_id, message id and emoji")
        payload = json.dumps({
            "chat": chat, "chat_id": chat_id, "account_id": account_ref,
            "message_id": message_id, "emoji": emoji,
        }).encode()
        request = urllib.request.Request(  # noqa: S310
            f"{self._base_url}/react", data=payload, method="POST",
            headers={"Content-Type": "application/json", "Authorization": f"Bearer {self._token}"},
        )
        try:
            with self._runner(request, timeout=self._timeout) as response:
                return json.loads(response.read().decode() or "{}")
        except urllib.error.HTTPError as error:
            detail = error.read().decode()[:200]
            raise RuntimeError(f"telegram-qr reaction failed: HTTP {error.code} {detail}") from error
        except (OSError, urllib.error.URLError) as error:
            raise RuntimeError("telegram-qr connector is unreachable") from error

    def read_reaction(self, *, account_ref: str, peer_id: str, message_id: str,
                      emoji: str) -> dict[str, object]:
        """Read only one exact native message's own chosen reactions."""
        if (not account_ref or not re.fullmatch(r'-?[1-9][0-9]*', peer_id)
                or not message_id.isdigit() or not 0 < int(message_id) <= 0x7fffffff):
            raise ValueError('exact Telegram reaction account/peer/message required')
        payload = {'account_id': account_ref, 'peer_id': peer_id,
                   'message_id': message_id, 'emoji': emoji}
        request = urllib.request.Request(f'{self._base_url}/react/readback',
            data=json.dumps(payload).encode(), method='POST',
            headers={'Content-Type':'application/json','Authorization':f'Bearer {self._token}'})
        with self._runner(request, timeout=self._timeout) as response:
            return json.loads(response.read())

    def typing(self, *, account_ref: str, peer_id: str, active: bool, thread_id: str = '') -> dict[str, object]:
        if not account_ref or not peer_id or type(active) is not bool:
            raise DeliveryNotSubmittedError('exact Telegram typing account/peer/active required')
        payload = {'account_id':account_ref, 'peer_id':peer_id, 'active':active, 'thread_id':thread_id}
        request = urllib.request.Request(f'{self._base_url}/typing', data=json.dumps(payload).encode(),
            method='POST', headers={'Content-Type':'application/json','Authorization':f'Bearer {self._token}'})
        with self._runner(request, timeout=self._timeout) as response:
            return json.loads(response.read())

    def edit_message(self, *, chat_id: str, account_ref: str, message_id: str,
                     expected_text: str, text: str, format: str | None = None) -> dict[str, object]:
        if not account_ref or not chat_id or not message_id or not expected_text or not text.strip() or format not in (None, 'telegram_markdown'):
            raise ValueError("Telegram edit requires account, chat, source and text")
        try:
            scope, native = message_id.split("|", 1)
            peer_id, native_id = native.rsplit(":", 1)
        except ValueError as error:
            raise ValueError("Telegram edit requires an exact stored message reference") from error
        if scope != account_ref or peer_id != chat_id or not native_id.isdigit():
            raise ValueError("Telegram edit message reference does not match the account and chat")
        payload = json.dumps({"account_id": account_ref, "chat_id": chat_id,
                              "message_id": message_id, "expected_text": expected_text,
                              "text": text, **({'format': format} if format else {})}).encode()
        request = urllib.request.Request(
            f"{self._base_url}/edit", data=payload, method="POST",
            headers={"Content-Type": "application/json", "Authorization": f"Bearer {self._token}"},
        )
        try:
            with self._runner(request, timeout=self._timeout) as response:
                result = json.loads(response.read().decode() or "{}")
        except urllib.error.HTTPError as error:
            detail = error.read().decode(errors="replace")[:200]
            if error.code in _CONNECTOR_REFUSED_HTTP:
                code = _connector_code(detail)
                message = ("Сообщение в Telegram уже изменилось. Обновите диалог перед новой правкой."
                           if code == "source_changed" else
                           f"Telegram отказал в изменении до отправки (HTTP {error.code}).")
                raise DeliveryNotSubmittedError(message) from error
            raise RuntimeError(f"telegram-qr edit outcome is unknown: HTTP {error.code}") from error
        except (OSError, urllib.error.URLError) as error:
            raise RuntimeError("telegram-qr edit outcome is unknown: connector is unreachable") from error
        if (result.get("ok") is not True or result.get("account_id") != account_ref
                or str(result.get("peer_id")) != chat_id or str(result.get("message_id")) != native_id
                or (result.get('input_text') != text or result.get('formatting_verified') is not True
                    if format else result.get('text') != text) or result.get("out") is not True
                or type(result.get("edit_date")) not in (int, float) or result["edit_date"] <= 0):
            raise RuntimeError("Telegram edit receipt could not be verified")
        return result


_GMAIL_PREFIX = "himalaya:"


# REMOVE_AFTER 2027-02-28: retire the Python Himalaya SMTP outbox and separate Sent append
# wrapper after the Rust mail adapter preserves stable IDs and truthful submission evidence.
class HimalayaGmailOutbox:
    """Send one explicitly approved Gmail reply through the configured Himalaya SMTP account.

    SMTP accepts a message; it never confirms that the recipient received
    it. The receipt therefore states ``smtp_accepted`` and carries the RFC
    Message-ID the transport accepted, so a consumer can tell an accepted
    letter from a confirmed one. A copy of the very same message is appended
    to the account's Sent mailbox, so the mailbox itself keeps the evidence;
    when that append fails the receipt names the reason instead of pretending
    the copy exists.
    """

    def __init__(
        self, *, binary: str = "/home/roomhacker/.cargo/bin/himalaya", config: str = "/home/roomhacker/.config/himalaya/config.toml",
        runner: Any = subprocess.run, sent_mailbox: str = "sent",
    ) -> None:
        self._binary, self._config, self._runner = binary, config, runner
        self._sent_mailbox = sent_mailbox

    def send_reply(self, *, account: str, sender: str, recipient: str, message_id: str, body: str, draft_id: str) -> str:
        return self.send_message(account=account, sender=sender, recipient=recipient,
            message_id=message_id, body=body, draft_id=draft_id, subject='Re: UserIO reply')

    @staticmethod
    def outgoing_message_id(account: str, draft_id: str) -> str:
        return hashlib.sha256((account+'\0'+draft_id).encode()).hexdigest()+'@userio.local'

    def _save_sent_copy(self, *, account: str, raw: str) -> str:
        """Append the sent message to the account's Sent mailbox.

        The append happens after SMTP already accepted the letter, so a
        failure here cannot undo the send. It is reported as an explicit
        reason so no consumer believes a Sent copy exists when it does not.
        """
        # Discover the provider's native Sent folder, which may be localized.
        # A discovery failure preserves legacy behavior and never retries SMTP.
        native_mailbox = self._sent_mailbox
        try:
            from .gmail_sent_reconciliation import resolve_native_sent_mailbox
            native_mailbox = resolve_native_sent_mailbox(self, account) or self._sent_mailbox
        except (RuntimeError, OSError, ValueError):
            pass
        try:
            completed = self._runner(
                [self._binary, "--config", self._config, "--account", account,
                 "message", "add", "--mailbox", native_mailbox],
                input=raw, text=True, capture_output=True, timeout=30, check=False,
            )
        except (OSError, subprocess.TimeoutExpired):
            return "not_saved_command_failed"
        if completed.returncode != 0:
            return "not_saved_rejected"
        return "saved"

    def send_message(self, *, account: str, sender: str, recipient: str, message_id: str,
                     body: str, draft_id: str, subject: str, in_reply_to: str | None = None) -> str:
        address = parseaddr(recipient)[1]
        from_address = parseaddr(sender)[1]
        if not account or not from_address or not address:
            raise ValueError("Gmail delivery requires account, sender and recipient")
        # A first message to a new contact has no message to answer, so it goes
        # out without an In-Reply-To reference.
        reference = (message_id if in_reply_to is None else in_reply_to).strip("<>")
        outgoing_id = self.outgoing_message_id(account, draft_id)
        mail = EmailMessage()
        mail['From'], mail['To'], mail['Subject'] = from_address, address, subject
        mail['Message-ID'] = '<'+outgoing_id+'>'
        if reference:
            mail['In-Reply-To'], mail['References'] = '<'+reference+'>', '<'+reference+'>'
        mail.set_content(body)
        raw = mail.as_string()
        try:
            completed = self._runner(
                [self._binary, "--config", self._config, "--account", account, "message", "send"],
                input=raw, text=True, capture_output=True, timeout=30, check=False,
            )
        except (OSError, subprocess.TimeoutExpired) as error:
            raise RuntimeError("Himalaya Gmail delivery did not complete") from error
        if completed.returncode != 0:
            detail = completed.stderr.strip().splitlines()[-1] if completed.stderr else "unknown Himalaya error"
            raise RuntimeError(f"Himalaya Gmail delivery failed: {detail[:240]}")
        # SMTP accepted the letter. Keep the evidence in the mailbox and say
        # exactly how far the delivery is proven.
        copy_state = self._save_sent_copy(account=account, raw=raw)
        return f"{_GMAIL_PREFIX}{account}:{draft_id}:{outgoing_id}:{copy_state}"


def stored_chat_fields(row, *, evaluator=None):
    """Presentation only; callers keep the exact owned row and public identity."""
    title = row["display_name"] or row["identity_id"] or row["sender"]
    preview = str(row["preview"] or "")
    unread = int(row["unread_count"])
    if evaluator is not None:
        result = evaluate_result(evaluator, "read.project_stored_chat_fields", {
            "title": title, "preview": preview, "unread": unread,
        })
        if (type(result) is not dict or set(result) != {"title", "last_message_snippet", "unread"}
                or type(result["title"]) is not str or result["title"] != title
                or type(result["unread"]) is not int or result["unread"] != unread
                or type(result["last_message_snippet"]) is not str
                or len(result["last_message_snippet"]) != min(len(preview), 500)
                or not preview.startswith(result["last_message_snippet"])):
            raise CoreBindingError()
        return result
    # REMOVE_AFTER 2027-03-31: retire Python stored-list display projection
    # after compiled scoped/unscoped parity and the existing selected cutover.
    return {"title": title, "last_message_snippet": preview[:500], "unread": unread}


class StoredChannelAdapter:
    """User-bound wrapper over UserIO's canonical conversations and draft queue."""

    channel: str | None = None

    def __init__(self, store: SQLiteUserIOStore, service: UserIOService, user_id: str) -> None:
        self._store, self._service, self._user_id = store, service, user_id

    # Hooks subclasses override to plug a real channel adapter without
    # touching the canonical UserIO store. Tests use these to inject mock
    # transports; production code can keep the default factory.
    def _build_channel(self) -> Any:
        return None

    def list(self, *, limit: int = 100) -> list[dict[str, Any]]:
        records = self._store.conversations(
            source=self.channel, limit=max(1, min(limit, 100)), user_id=self._user_id
        )
        evaluator = store_read_evaluator(self._store)
        return [
            {
                "id": record["id"],
                "channel": _public_channel(str(record["source"])),
                **stored_chat_fields(record, evaluator=evaluator),
            }
            for record in records
        ]

    def read(
        self, *, chat_id: str | None = None, message_id: str | None = None
    ) -> dict[str, Any]:
        if bool(chat_id) == bool(message_id):
            raise ValueError("provide exactly one of chat_id or message_id")
        if chat_id:
            record = self._store.conversation(chat_id, user_id=self._user_id, text_limit=65_536)
            if record is None or not self._matches(str(record["source"])):
                raise KeyError("chat not found")
            return {"chat": record}
        source = self.channel
        record = self._store.message(
            str(message_id), source=source, user_id=self._user_id, text_limit=65_536
        )
        if record is None or not self._matches(str(record["source"])):
            raise KeyError("message not found")
        return {"message": record}

    def download(self, *, file_ref: str) -> ChannelFile:
        del file_ref
        raise AdapterNotSupported("not supported by adapter")


    def _matches(self, source: str) -> bool:
        if self.channel is None:
            return True
        if self.channel == "mail":
            return source in {"mail", "email", "gmail"} or source.startswith(("gmail:", "email:"))
        if self.channel == "matrix":
            return source == "matrix" or source.startswith("matrix:")
        return source == self.channel


class DionChannelAdapter(StoredChannelAdapter):
    channel = "dion"

    def download(self, *, file_ref: str, attachment_index: int = 0,
                 max_bytes: int | None = None) -> ChannelFile:
        from .dion_chat import download_owned_attachment
        return download_owned_attachment(self._service, self._user_id, file_ref,
                                         attachment_index=attachment_index,
                                         max_bytes=max_bytes)


class YandexChannelAdapter(StoredChannelAdapter):
    channel = "yandex"


class MailChannelAdapter(StoredChannelAdapter):
    channel = "mail"

    def __init__(self, store: SQLiteUserIOStore, service: UserIOService, user_id: str, *, channel_factory=None) -> None:
        super().__init__(store, service, user_id)
        self._channel_factory = channel_factory
        self._himalaya_channels: dict[str, Any] = {}

    def _build_channel(self) -> Any:
        if self._channel_factory is not None:
            return self._channel_factory()
        from .channels.email import EmailChannel
        return EmailChannel.from_env()

    def _himalaya_channel(self, alias: str | None) -> Any:
        """EmailChannel for one himalaya account, cached per alias."""
        key = alias or ""
        if key not in self._himalaya_channels:
            from .channels.email import EmailChannel
            self._himalaya_channels[key] = EmailChannel.from_himalaya(alias)
        return self._himalaya_channels[key]

    def download(self, *, file_ref: str) -> ChannelFile:
        # Injected channels (tests, embedders) keep the legacy integer-uid flow.
        if self._channel_factory is not None:
            return self._download_uid(file_ref)
        # Production: store ids are RFC822 Message-IDs. Trade one for an IMAP
        # UID on the account the conversation belongs to, then stream whatever
        # attachment that message carries (or the named one).
        message_ref, _, wanted = str(file_ref).partition(":")
        message = self._store.message(message_ref, user_id=self._user_id)
        if message is None:
            raise AdapterNotSupported(
                f"email message {message_ref!r} not found in the local store",
            )
        source = str(message.get("source") or "")
        if source not in {"mail", "email", "gmail"} and not source.startswith("gmail:"):
            raise AdapterNotSupported(f"message {message_ref!r} is not an email message")
        alias = source.partition(":")[2] or None
        peer = str(message.get("sender") or "").strip()
        try:
            channel = self._himalaya_channel(alias)
        except Exception as exc:
            raise AdapterNotSupported(f"email channel for {source!r} not configured: {exc}") from exc
        transport = getattr(channel, "_transport", None)
        message_id_header = str(message.get("message_id") or message_ref)
        try:
            uid = transport.search_uid_by_message_id(message_id_header)
            if uid is None:
                raise AdapterNotSupported(
                    f"email message {message_ref!r} is not in the account's INBOX "
                    f"anymore (archived or deleted on the server)",
                )
            media = asyncio.run(channel.download_media(
                chat=peer,
                message=SimpleNamespace(id=uid, filename=wanted or None),
            ))
        except AdapterNotSupported:
            raise
        except Exception as exc:
            raise AdapterNotSupported(f"email download failed for {message_ref!r}: {exc}") from exc
        return ChannelFile(
            filename=str(media.filename or f"attachment-{uid}"),
            content_type=str(media.mime_type or "application/octet-stream"),
            data=bytes(media.data or b""),
        )

    def _download_uid(self, file_ref: str) -> ChannelFile:
        try:
            uid = int(file_ref)
        except (TypeError, ValueError) as exc:
            raise AdapterNotSupported(f"email download requires integer uid, got {file_ref!r}") from exc
        message = self._store.message(str(uid), user_id=self._user_id)
        if message is None or str(message.get("source") or "") not in {"mail", "email", "gmail"} \
                and not str(message.get("source") or "").startswith("gmail:"):
            raise KeyError(f"email message {uid} not found")
        peer = str(message.get("sender") or "").strip()
        if not peer:
            raise AdapterNotSupported("email message has no peer")
        try:
            channel = self._build_channel()
        except Exception as exc:
            raise AdapterNotSupported(f"email channel not configured: {exc}") from exc
        try:
            media = asyncio.run(channel.download_media(chat=peer, message=uid))
        except Exception as exc:
            raise AdapterNotSupported(f"email download failed for uid {uid}: {exc}") from exc
        return ChannelFile(
            filename=str(media.filename or f"attachment-{uid}"),
            content_type=str(media.mime_type or "application/octet-stream"),
            data=bytes(media.data or b""),
        )


class TelegramChannelAdapter(StoredChannelAdapter):
    channel = "telegram"

    def __init__(self, store: SQLiteUserIOStore, service: UserIOService, user_id: str, *, bridge_url: str | None = None, runner: Any = urllib.request.urlopen) -> None:
        super().__init__(store, service, user_id)
        self._bridge_url = (bridge_url or os.environ.get("USERIO_TELEGRAM_QR_URL", "")).rstrip("/")
        self._runner = runner

    @staticmethod
    def _promote_group_author(message: dict[str, Any]) -> dict[str, Any]:
        result = dict(message)
        for attachment in result.get("attachments", []):
            if attachment.get("kind") != "telegram_routing":
                continue
            try:
                routing = json.loads(str(attachment.get("provider_ref") or ""))
            except (TypeError, ValueError):
                continue
            if not isinstance(routing, dict):
                continue
            author_id = str(routing.get("author_id") or "").strip()
            author_name = str(routing.get("author_name") or "").strip()
            if author_id or author_name:
                result["author"] = {"id": author_id, "name": author_name}
            result["addressed_to_owner"] = bool(routing.get("addressed"))
            break
        return result

    def _refresh_history(
        self, chat: dict[str, Any], *, before_id: int | None = None,
        history_limit: int = 50,
    ) -> dict[str, Any]:
        key = (
            self._user_id,
            str(chat.get("account_ref") or ""),
            str(chat.get("peer_id") or ""),
            before_id,
            history_limit,
        )
        return TELEGRAM_HISTORY_REFRESH.refresh(
            key,
            lambda: self._refresh_history_now(
                chat, before_id=before_id, history_limit=history_limit,
            ),
        )

    def _refresh_history_now(
        self, chat: dict[str, Any], *, before_id: int | None = None,
        history_limit: int = 50,
    ) -> dict[str, Any]:
        """Reconcile a bounded, owned chat on its existing provider connection.

        The ingress owns authentication and history ingestion. Reconciliation
        never sends replies, marks Telegram messages read, or replays AI work.
        """
        account_ref = str(chat.get("account_ref") or "")
        peer_id = str(chat.get("peer_id") or "")
        account = next((item for item in self._store.accounts(user_id=self._user_id)
                        if item["id"] == account_ref), None)
        credential = os.environ.get("USERIO_API_TOKEN", "")
        if not self._bridge_url or not credential:
            return {"status": "cache_only", "fresh": False, "reason": "bridge_not_configured"}
        if (not account or not account.get("enabled")
                or "read" not in account.get("capabilities", [])
                or account.get("provider") != "telegram"
                or not peer_id.isascii() or not peer_id.lstrip("-").isdigit()):
            return {"status": "cache_only", "fresh": False, "reason": "account_or_peer_unavailable"}
        request = urllib.request.Request(
            self._bridge_url + "/reconcile",
            data=json.dumps({
                "account_id": account_ref, "peer_id": peer_id, "limit": history_limit,
                "scan": True,
                **({"before_id": before_id} if before_id is not None else {}),
            }).encode(),
            headers={"Authorization": "Bearer " + credential, "Content-Type": "application/json"},
            method="POST",
        )
        try:
            with self._runner(request, timeout=25) as response:
                receipt = json.loads(response.read(65536))
            if receipt.get("account_id") != account_ref or str(receipt.get("peer_id")) != peer_id:
                raise ValueError("unexpected reconciliation identity")
            return {"status": "refreshed", "fresh": True, "history_limit": history_limit,
                    "mirrored": int(receipt.get("mirrored", 0)),
                    **({"oldest_id": int(receipt["oldest_id"]),
                        "has_more": bool(receipt["has_more"])}
                       if "oldest_id" in receipt and "has_more" in receipt else {})}
        except (OSError, ValueError, TypeError) as error:
            # Exception bodies can contain provider details. Return a safe code,
            # and explicitly distinguish cached history from verified freshness.
            return {"status": "failed", "fresh": False,
                    "error": type(error).__name__}

    def _promote_author(self, message: dict[str, Any], chat: dict[str, Any]) -> dict[str, Any]:
        result = self._promote_group_author(message)
        author = result.get("author")
        if not author and result.get("direction") == "outgoing":
            account_ref = str(chat.get("account_ref") or "")
            account = next((item for item in self._store.accounts(user_id=self._user_id)
                            if item["id"] == account_ref), None)
            if account:
                author = {"id": account_ref.removeprefix("telegram:"),
                          "name": str(account.get("display_name") or "Вы")}
            else:
                author = {"id": "", "name": "Вы"}
        elif not author and str(chat.get("peer_id") or "").isdigit():
            author = {"id": str(chat["peer_id"]), "name": str(result.get("sender") or "")}
        if author:
            result["author"] = author
            if author.get("name"):
                result["sender"] = author["name"]
        return result

    def read(
        self, *, chat_id: str | None = None, message_id: str | None = None,
        before_id: int | None = None, history_limit: int = 50,
    ) -> dict[str, Any]:
        if before_id is not None and (chat_id is None or message_id is not None or
                type(before_id) is not int or not 1 <= before_id <= 2_147_483_647):
            raise ValueError("Telegram history requires chat_id and valid before_id")
        if type(history_limit) is not int or not 1 <= history_limit <= 100:
            raise ValueError("Telegram history_limit must be between 1 and 100")
        result = super().read(chat_id=chat_id, message_id=message_id)
        if "chat" in result:
            sync = self._refresh_history(result["chat"], before_id=before_id, history_limit=history_limit)
            if sync["fresh"]:
                result = super().read(chat_id=chat_id)
            if before_id is not None:
                result["chat"]["messages"] = self._store.telegram_history_page(
                    str(chat_id), before_id=before_id, limit=history_limit, user_id=self._user_id)
            result["sync"] = sync
            result["chat"] = dict(result["chat"])
            result["chat"]["messages"] = [
                self._promote_author(message, result["chat"])
                for message in result["chat"].get("messages", [])
            ]
        if "message" in result:
            conversation_id = str(result["message"].get("conversation_id") or "")
            chat = self._store.conversation(conversation_id, user_id=self._user_id) or {}
            result["message"] = self._promote_author(result["message"], chat)
        return result

    def download(self, *, file_ref: str, attachment_index: int = 0,
                 max_bytes: int | None = None) -> ChannelFile:
        if type(attachment_index) is not int or not 0 <= attachment_index < 8:
            raise ValueError("invalid_attachment_index")
        original_file_ref = file_ref
        if file_ref.startswith("telegram:"):
            candidate_refs = [file_ref, file_ref.removeprefix("telegram:")]
        else:
            # The MCP surface removes its channel prefix. Prefer the exact
            # account-scoped database key before considering a legacy raw id.
            candidate_refs = ["telegram:" + file_ref, file_ref]
        message = None
        for candidate_ref in dict.fromkeys(candidate_refs):
            message = self._store.message(candidate_ref, source="telegram", user_id=self._user_id)
            if message is not None:
                file_ref = candidate_ref
                break
        if message is None:
            raise AdapterNotSupported(f"Telegram message {original_file_ref!r} is not available locally")
        media = [item for item in self._store.attachments_for_message(
            source="telegram", message_id=file_ref, user_id=self._user_id)
            if str(item.get("kind") or "").lower() != "telegram_routing"]
        selected = next((item for item in media if item.get("idx") == attachment_index), None)
        if selected is None:
            raise AdapterNotSupported(
                f"Telegram attachment {attachment_index} for message {original_file_ref!r} is not available locally"
            )
        bridge_context = None
        if '|' not in file_ref:
            chat = self._store.conversation(str(message.get('conversation_id') or ''), user_id=self._user_id) or {}
            account_ref = str(chat.get('account_ref') or '')
            peer_id = str(chat.get('peer_id') or '')
            if re.fullmatch(r'telegram:[0-9]+', account_ref) and file_ref.rsplit(':', 1)[0] == peer_id:
                bridge_context = {'account_id': account_ref}
        return _download_via_bridge(
            channel="telegram",
            message=message,
            file_ref=file_ref,
            bridge_url=self._bridge_url,
            token_env="USERIO_API_TOKEN",
            chat_field="chat",
            chat_id_field="chat_id",
            message_field="message_id",
            runner=self._runner,
            max_bytes=max_bytes,
            bridge_context=bridge_context,
        )

    def download_for_ai(self, *, file_ref: str, max_bytes: int,
                        attachment_index: int = 0) -> ChannelFile:
        return self.download(file_ref=file_ref,attachment_index=attachment_index,max_bytes=max_bytes)


class WhatsAppChannelAdapter(StoredChannelAdapter):
    channel = "whatsapp"

    def __init__(self, store: SQLiteUserIOStore, service: UserIOService, user_id: str, *, bridge_url: str | None = None, runner: Any = urllib.request.urlopen) -> None:
        super().__init__(store, service, user_id)
        self._bridge_url = (bridge_url or os.environ.get("USERIO_WHATSAPP_BRIDGE_URL", "")).rstrip("/")
        self._runner = runner

    def _download_source(self, file_ref):
        message=self._store.message(file_ref,source='whatsapp',user_id=self._user_id)
        conv=self._store.conversation(message['conversation_id'],user_id=self._user_id) if message else None
        ref=str(conv.get('account_ref') or '') if conv else ''
        if ':account-' in ref:
            peer=str(conv.get('peer_id') or conv['sender'])
            prefix=ref+'|'+peer+':'
            if not file_ref.startswith(prefix):raise ValueError('WhatsApp source identity changed')
            return file_ref[len(prefix):],{**message,'sender':peer},{'user_id':self._user_id,'account_ref':ref}
        return re.sub(r'^account-\d+:','',file_ref),message,{}

    def download(self, *, file_ref: str) -> ChannelFile:
        # Store ids are "{slot}:{baileys_id}" but the bridge (and Baileys'
        # store) know the bare id, so strip the slot prefix. The chat jid the
        # bridge needs is the message's sender.
        bare_ref,message,context=self._download_source(file_ref)
        return _download_via_bridge(
            channel="whatsapp",
            message=message,
            file_ref=bare_ref,
            bridge_url=self._bridge_url,
            token_env="USERIO_API_TOKEN",
            chat_field="chat",
            chat_id_field="chat_id",
            message_field="message_id",
            runner=self._runner,
            bridge_context=context,
        )

    def download_for_ai(self, *, file_ref: str, max_bytes: int) -> ChannelFile:
        bare_ref,message,context=self._download_source(file_ref)
        return _download_via_bridge(
            channel="whatsapp",
            message=message,
            file_ref=bare_ref,
            bridge_url=self._bridge_url,
            token_env="USERIO_API_TOKEN",
            chat_field="chat",
            chat_id_field="chat_id",
            message_field="message_id",
            runner=self._runner,
            max_bytes=max_bytes,
            bridge_context=context,
        )


class MatrixChannelAdapter(StoredChannelAdapter):
    """Canonical Matrix conversations. Ingress is handled by MatrixReader; writes are draft-only here."""

    channel = "matrix"


class VKChannelAdapter(StoredChannelAdapter):
    channel = "vk"

    def __init__(self, store: SQLiteUserIOStore, service: UserIOService, user_id: str) -> None:
        super().__init__(store, service, user_id)

    def list_attachments(self, *, message_id: str) -> list[dict[str, Any]]:
        return self._store.attachments_for_message(
            source="vk", message_id=message_id, user_id=self._user_id,
        )

    def download(self, *, file_ref: str) -> ChannelFile:
        # The bytes always live in the VK browser extension's IndexedDB. The
        # command channel asks every live extension agent for the blob (the
        # profile that captured the message has it) and streams the winner back.
        record = self._store.attachment_by_id(file_ref, user_id=self._user_id)
        message_id = ""
        if record is None:
            # Fall back: caller may have passed "{message_id}:{idx}" if attachment_id
            # round-trip is broken.
            message_id, sep, idx = file_ref.partition(":")
            attachments = self._store.attachments_for_message(
                source="vk", message_id=message_id, user_id=self._user_id,
            )
            record = next(
                (a for a in attachments if str(a.get("idx")) == idx),
                None,
            )
            if record is None:
                raise AdapterNotSupported(
                    f"vk attachment {file_ref!r} not found in the local store; "
                    "VK bytes live in the browser extension's IndexedDB, and this "
                    "message was never captured",
                )
        else:
            message_id = str(record.get("message_id") or "")
        # Resolve peer_id from the stored message; the gateway keys blobs on it.
        message_row = (
            self._store.message(message_id, source="vk", user_id=self._user_id)
            if message_id else None
        )
        peer_id = ""
        if message_row is not None:
            # VK stores the actual peer (chat/user id) in `sender`; display_name
            # already lives in conversations.name.
            peer_id = str(message_row.get("sender") or "")
        locator = {
            "peer_id": peer_id,
            "msg_id": str(record.get("message_id") or ""),
            "idx": int(record.get("idx") or 0),
        }
        result = self._fetch_via_agents(locator)
        data = base64.b64decode(result.get("bytes_base64") or "")
        if not data:
            raise AdapterNotSupported(
                f"vk agent {result.get('agent')!r} returned empty bytes for {file_ref!r}",
            )
        return ChannelFile(
            filename=str(
                record.get("filename") or result.get("filename")
                or f"vk-{record.get('attachment_id') or file_ref}",
            ),
            content_type=str(
                record.get("content_type") or result.get("content_type")
                or "application/octet-stream",
            ),
            data=data,
        )

    def _fetch_via_agents(self, locator: dict[str, Any]) -> dict[str, Any]:
        """Ask every live extension agent for the blob; the capturing profile wins."""
        from . import agent_channel

        username = self._service._store.owner().username
        try:
            live = [a["agent_id"] for a in agent_channel.status(user=username).get("agents", [])]
        except Exception as error:
            raise AdapterNotSupported(f"vk agent channel unavailable: {error}") from error
        if not live:
            raise AdapterNotSupported(
                "no VK extension agent is online; open the browser whose extension "
                "captured this message and try again",
            )
        errors: list[str] = []
        for agent_id in live:
            try:
                result = agent_channel.call(
                    agent_id, "vk_attachment_bytes", locator, user=username, timeout_sec=45.0,
                )
            except RuntimeError as error:
                errors.append(f"{agent_id}: {error}")
                continue
            result["agent"] = agent_id
            return result
        raise AdapterNotSupported(
            f"no online VK agent holds attachment {locator['peer_id']}:{locator['msg_id']}"
            f"#{locator['idx']}; tried: {'; '.join(errors)}",
        )


class AndroidSmsChannelAdapter(StoredChannelAdapter):
    channel = "sms"

    def _sync(self) -> None:
        gateway = self._service.sms_gateway
        if gateway is None or self._service.sms_user_id != self._user_id:
            raise AdapterNotSupported("Android SMS adapter is not configured for this UserIO user")
        native = next((a for a in self._store.accounts(user_id=self._user_id) if a['enabled'] and a.get('credential_ref')=='sms-native:default'),None)
        # The maintained native ingress owns incremental system-store history.
        # A passive MCP read must not use the empty notification queue instead.
        for message in ([] if native is not None else gateway.inbound()):
            if not isinstance(message,InboxMessage):
                message=InboxMessage('sms',message.message_id,message.sender,message.body,message.received_at)
            self._service.receive(message, route_id=self._service.sms_route_id, user_id=self._user_id,account_ref=native['id'] if native else '')
        for account in self._store.accounts(user_id=self._user_id):
            ref=str(account.get('credential_ref') or '')
            if account['provider']!='sms' or not account['enabled'] or 'read' not in account['capabilities'] or not ref.startswith('sms-agent:'): continue
            for row in gateway.inbound(device_id=ref.removeprefix('sms-agent:')):
                message=InboxMessage('sms',row.message_id,row.sender,row.body,row.received_at)
                self._service.receive(message,route_id=self._service.sms_route_id,user_id=self._user_id,account_ref=account['id'])

    def list(self, *, limit: int = 100) -> list[dict[str, Any]]:
        self._sync()
        return super().list(limit=limit)

    def download(self, *, file_ref: str) -> ChannelFile:
        raise AdapterNotSupported(
            "Android SMS adapter does not deliver attachments. The gateway only relays SMS bodies; "
            "if the message body is `[MMS]` it surfaces as text only and there are no bytes to fetch.",
        )


class MaxChannelAdapter(StoredChannelAdapter):
    """Canonical MAX (oneme.ru) conversations.

    Ingest runs in the dedicated userio-max-ingress service (WebSocket DISPATCH
    -> ingress HTTP); approved drafts deliver through the service-owned
    MaxClient (MSG_SEND). This adapter only exposes the stored view.
    """

    channel = "max"

    def list(self, *, limit: int = 100) -> list[dict[str, Any]]:
        chats = super().list(limit=limit)
        names = {r["id"]: r.get("display_name") for r in self._store.conversations(
            source="max", limit=max(1, min(limit, 100)), user_id=self._user_id)}
        return [{**chat, "title": names.get(chat["id"]) or chat["title"]} for chat in chats]

    def download(self, *, file_ref: str, attachment_index: int = 0) -> ChannelFile:
        if type(attachment_index) is not int or not 0 <= attachment_index < 8:
            raise ValueError("invalid_attachment_index")
        message = self._store.message(file_ref, source="max", user_id=self._user_id)
        if message is None:
            raise KeyError("MAX message not found")
        conversation = self._store.conversation(str(message.get("conversation_id") or ""),
                                                user_id=self._user_id)
        if conversation is None or conversation.get("source") != "max":
            raise KeyError("MAX conversation not found")
        attachments = self._store.attachments_for_message(
            source="max", message_id=file_ref, user_id=self._user_id)
        if not any(item.get("idx") == attachment_index for item in attachments):
            raise KeyError("MAX attachment not found")
        from .matrix_max_media import download as download_max
        return download_max(self._service, self._user_id, conversation, message,
                            max_bytes=2 * 1024 * 1024, attachment_index=attachment_index)

    def download_for_ai(self, *, file_ref: str, max_bytes: int,
                        attachment_idx: int = 0) -> ChannelFile:
        """Read only the public thumbnail already displayed for an owned sticker."""
        record = self._store.message(file_ref, source="max", user_id=self._user_id)
        if record is None:
            raise KeyError("MAX message not found")
        item = next((a for a in record.get("attachments", [])
                     if a.get("idx") == attachment_idx and a.get("kind") == "sticker"), None)
        if not item:
            raise AdapterNotSupported("MAX attachment has no public sticker thumbnail")
        url = str(item.get("src") or "")
        parsed = urllib.parse.urlsplit(url)
        if (parsed.scheme != "https" or parsed.netloc != "i.oneme.ru"
                or parsed.path != "/getSmile"
                or not set(urllib.parse.parse_qs(parsed.query)) <= {"smileId", "smileType"}):
            raise AdapterNotSupported("MAX sticker thumbnail is unavailable")
        limit = min(max(1, max_bytes), 2 * 1024 * 1024)
        with urllib.request.urlopen(url, timeout=10) as response:
            data = response.read(limit + 1)
        if not data or len(data) > limit:
            raise AdapterNotSupported("MAX sticker thumbnail exceeds the image budget")
        mime = ("image/png" if data.startswith(b"\x89PNG\r\n\x1a\n") else
                "image/jpeg" if data.startswith(b"\xff\xd8\xff") else
                "image/gif" if data.startswith((b"GIF87a", b"GIF89a")) else
                "image/webp" if data.startswith(b"RIFF") and data[8:12] == b"WEBP" else "")
        if not mime:
            raise AdapterNotSupported("MAX thumbnail is not a supported image")
        if mime == "image/gif":
            # The existing Fast Agent dependency supplies Pillow. Send the
            # first frame as PNG; inference need not consume an animation.
            from PIL import Image
            with Image.open(io.BytesIO(data)) as frame:
                if frame.width * frame.height > 1024 * 1024:
                    raise AdapterNotSupported("MAX thumbnail exceeds the pixel budget")
                frame.seek(0)
                output = io.BytesIO()
                frame.convert("RGBA").save(output, format="PNG")
                data = output.getvalue()
            if len(data) > limit:
                raise AdapterNotSupported("MAX first frame exceeds the image budget")
            mime = "image/png"
        return ChannelFile("max-sticker", mime, data)


def _download_via_bridge(
    *, channel: str, message: dict[str, object] | None, file_ref: str,
    bridge_url: str, token_env: str,
    chat_field: str, chat_id_field: str, message_field: str,
    runner: Any = urllib.request.urlopen, timeout: float = 60.0,
    max_bytes: int | None = None,
    bridge_context: Mapping[str, str] | None = None,
) -> ChannelFile:
    """Single-shot HTTP round-trip to a media bridge.

    Both Telegram (USERIO_TELEGRAM_QR_URL) and WhatsApp (USERIO_WHATSAPP_BRIDGE_URL)
    expose `POST /download` with the same JSON contract. We POST `{chat, chat_id,
    message_id}` and expect the bridge to either return raw bytes with
    `Content-Disposition: attachment` or a JSON `{error: ...}`.
    """
    if message is None:
        raise AdapterNotSupported(
            f"{channel} message {file_ref!r} not found in the local store; "
            f"the bridge has nothing to download.",
        )
    if not bridge_url:
        raise AdapterNotSupported(
            f"{channel} bridge URL is not configured; set USERIO_TELEGRAM_QR_URL or "
            f"USERIO_WHATSAPP_BRIDGE_URL before downloading attachments.",
        )
    token = os.environ.get(token_env, "")
    sender = str(message.get("sender") or "").strip()
    if not sender:
        raise AdapterNotSupported(f"{channel} message {file_ref!r} has no peer")
    payload = json.dumps({
        chat_field: sender,
        chat_id_field: sender,
        message_field: str(file_ref),
        **({"max_bytes": max_bytes} if max_bytes is not None else {}),
        **(bridge_context or {}),
    }).encode()
    request = urllib.request.Request(
        f"{bridge_url}/download",
        data=payload, method="POST",
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {token}",
        },
    )
    try:
        with runner(request, timeout=timeout) as response:
            content_type = response.headers.get("Content-Type", "") or ""
            filename_header = response.headers.get("X-Filename", "") or ""
            disposition = response.headers.get("Content-Disposition", "") or ""
            data = response.read() if max_bytes is None else response.read(max_bytes + 1)
    except urllib.error.HTTPError as error:
        # Error bodies are controlled by the bridge and must stay bounded too.
        detail = error.read(201).decode(errors="replace")[:200]
        raise AdapterNotSupported(
            f"{channel} bridge refused download: HTTP {error.code} {detail or error.reason}",
        ) from error
    except (OSError, urllib.error.URLError) as error:
        raise AdapterNotSupported(f"{channel} bridge is unreachable: {error}") from error
    if max_bytes is not None and len(data) > max_bytes:
        raise AdapterNotSupported(
            f"{channel} media exceeds the bounded AI image limit"
        )
    if "application/json" in content_type.lower():
        try:
            payload_obj = json.loads(data.decode() or "{}")
        except json.JSONDecodeError:
            payload_obj = {}
        if isinstance(payload_obj, dict) and payload_obj.get("error"):
            raise AdapterNotSupported(f"{channel} bridge returned error: {payload_obj['error']}")
    filename = str(filename_header).strip()
    if disposition:
        encoded_match = re.search(r"filename\*\s*=\s*UTF-8''([^;\s]+)", disposition, flags=re.IGNORECASE)
        if encoded_match:
            filename = urllib.parse.unquote(encoded_match.group(1), encoding="utf-8", errors="replace")
        elif not filename:
            match = re.search(r'filename="?([^";]+)', disposition, flags=re.IGNORECASE)
            if match:
                filename = match.group(1).strip()
    if not filename:
        filename = f"{channel}-{file_ref}"
    return ChannelFile(
        filename=filename,
        content_type=content_type.split(";", 1)[0] or "application/octet-stream",
        data=bytes(data),
    )

    def read(self, *, chat_id: str | None = None, message_id: str | None = None) -> dict[str, Any]:
        self._sync()
        return super().read(chat_id=chat_id, message_id=message_id)


class ChatGPTCDPMcpClient:
    """Small persistent stdio client for the local chatgpt-cdp-mcp sidecar."""

    def __init__(self, command: str | None = None) -> None:
        command = command or os.environ.get("USERIO_CHATGPT_CDP_MCP_COMMAND", "")
        if not command.strip():
            raise AdapterNotSupported(
                "ChatGPT CDP adapter is not configured; set USERIO_CHATGPT_CDP_MCP_COMMAND"
            )
        self._command = shlex.split(command)
        self._process: subprocess.Popen[str] | None = None
        self._request_id = 0
        self._lock = threading.Lock()

    def call(self, name: str, arguments: Mapping[str, Any]) -> dict[str, Any]:
        started = time.perf_counter()
        try:
            with self._lock:
                self._start()
                result = self._request("tools/call", {"name": name, "arguments": dict(arguments)})
            content = result.get("content")
            if not isinstance(content, list) or not content or not isinstance(content[0], Mapping):
                raise RuntimeError("chatgpt-cdp-mcp returned an invalid tool result")
            text = content[0].get("text")
            if not isinstance(text, str):
                raise RuntimeError("chatgpt-cdp-mcp returned a non-text tool result")
            value = json.loads(text)
            if not isinstance(value, dict):
                raise RuntimeError("chatgpt-cdp-mcp returned a non-object tool result")
            return value
        finally:
            try:
                CHATGPT_REQUEST_TRACE.record(
                    initiator="userio_cdp", executor="cdp_sidecar", kind="delegated",
                    operation=name if name in {"list_chats", "export_chat", "send_message"} else "other",
                    endpoint="cdp_sidecar", latency_ms=(time.perf_counter()-started)*1000)
            except Exception:
                pass  # A failed observer must not change the MCP delivery receipt.

    def _start(self) -> None:
        if self._process is not None and self._process.poll() is None:
            return
        try:
            self._process = subprocess.Popen(
                self._command,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL,
                text=True,
                bufsize=1,
            )
        except OSError as error:
            raise AdapterNotSupported(f"could not start chatgpt-cdp-mcp: {error}") from error
        self._request(
            "initialize",
            {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "universal-userio", "version": "0.1.0"}},
        )
        assert self._process.stdin is not None
        self._process.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}}) + "\n")
        self._process.stdin.flush()

    def _request(self, method: str, params: Mapping[str, Any]) -> dict[str, Any]:
        process = self._process
        if process is None or process.stdin is None or process.stdout is None:
            raise RuntimeError("chatgpt-cdp-mcp is not running")
        self._request_id += 1
        request_id = self._request_id
        process.stdin.write(json.dumps({"jsonrpc": "2.0", "id": request_id, "method": method, "params": dict(params)}) + "\n")
        process.stdin.flush()
        while True:
            line = process.stdout.readline()
            if not line:
                raise RuntimeError("chatgpt-cdp-mcp closed its stdio transport")
            response = json.loads(line)
            if response.get("id") != request_id:
                continue
            if "error" in response:
                message = response["error"].get("message", "unknown MCP error")
                raise AdapterNotSupported(f"chatgpt-cdp-mcp: {message}")
            result = response.get("result")
            if not isinstance(result, dict):
                raise RuntimeError("chatgpt-cdp-mcp returned an invalid JSON-RPC result")
            return result


_chatgpt_cdp_client: ChatGPTCDPMcpClient | None = None
_chatgpt_cdp_client_lock = threading.Lock()


def _configured_chatgpt_cdp_client() -> ChatGPTCDPMcpClient:
    """Keep opaque refs valid across independent UserIO MCP requests."""
    global _chatgpt_cdp_client
    with _chatgpt_cdp_client_lock:
        if _chatgpt_cdp_client is None:
            _chatgpt_cdp_client = ChatGPTCDPMcpClient()
        return _chatgpt_cdp_client


def _chatgpt_stage_draft(
    *, service: Any, user_id: str, chat_ref: str, chat: Mapping[str, Any],
    text: str, account_ref: str = "",
) -> ReplyDraft:
    """Prepare a ChatGPT draft without a provider send or automatic AI listener."""
    if not isinstance(text, str) or not text.strip() or len(text) > 16_000:
        raise ValueError("ChatGPT draft text must be nonempty and at most 16000 characters")
    if not isinstance(chat_ref, str) or not chat_ref or len(chat_ref) > 256:
        raise ValueError("ChatGPT chat reference is invalid")
    if not isinstance(chat, Mapping) or str(chat.get("id") or chat.get("chatRef") or "") != chat_ref:
        raise ValueError("ChatGPT chat identity mismatch")
    messages = chat.get("messages")
    if not isinstance(messages, list) or not messages:
        raise ValueError("ChatGPT conversation has no verified message for a draft anchor")
    latest = next(
        (m for m in reversed(messages) if isinstance(m, Mapping)
         and m.get("role") in {"user", "assistant"} and isinstance(m.get("text"), str)
         and m["text"].strip()), None,
    )
    if latest is None:
        raise ValueError("ChatGPT conversation has no valid draft anchor")
    native_ref = str(latest.get("node_id") or latest.get("messageRef") or latest.get("id") or "")
    if not native_ref or len(native_ref) > 256:
        raise ValueError("ChatGPT latest message reference is unavailable")
    source = "chatgpt:" + account_ref if account_ref else "chatgpt"
    ingress = InboxMessage(
        source, native_ref, chat_ref, latest["text"], time.time(),
        reconciliation=True, peer_id=chat_ref,
    )
    conversation_id, _ = service.receive(ingress, route_id="chatgpt", user_id=user_id)
    create = getattr(service, "create_manual_draft", None)
    if callable(create):
        return create(conversation_id, body=text, user_id=user_id)
    # The current service exposes canonical persistence, not the legacy helper.
    persist = getattr(service, "_persist_reply_draft", None)
    if not callable(persist):
        raise AdapterNotSupported("UserIO draft staging is unavailable")
    draft = ReplyDraft("draft_" + uuid.uuid4().hex, conversation_id, text, "proposed")
    persist(draft, user_id=user_id)
    return draft


def _read_chat_summary(chat_id, channel, title, preview, unread, *, error, evaluator=None):
    """Typed list identity, preserving each read adapter's lexical defaults."""
    if evaluator is not None:
        try:
            outcome = evaluate_result(evaluator, 'read.project_chat_summary', {
                'id':chat_id if isinstance(chat_id,str) else None, 'channel':channel,
                'title':title, 'preview':preview, 'unread':unread})
            if (type(outcome) is dict and set(outcome) == {'valid','summary'}
                    and outcome['valid'] is True and type(outcome['summary']) is dict):
                summary = outcome['summary']
                if (set(summary) == {'id','channel','title','last_message_snippet','unread'}
                        and type(summary['id']) is str and summary['id'] and summary['id'] == chat_id
                        and summary['channel'] == channel and summary['title'] == title
                        and type(summary['unread']) is type(unread) and summary['unread'] == unread
                        and type(summary['last_message_snippet']) is str
                        and len(summary['last_message_snippet']) == min(len(preview), 500)
                        and preview.startswith(summary['last_message_snippet'])):
                    return summary
        except CoreBindingError:
            pass
        raise RuntimeError(error)
    # REMOVE_AFTER 2027-03-31: remove duplicate Python summary reference after
    # compiled parity on existing read lists; retain adapter account/lookup rules.
    if (not isinstance(chat_id, str) or not chat_id or type(channel) is not str or not channel
            or type(title) is not str or type(preview) is not str
            or not (type(unread) is bool or type(unread) is int and unread == 0)):
        raise RuntimeError(error)
    return {'id':chat_id,'channel':channel,'title':title,
            'last_message_snippet':preview[:500],'unread':unread}


class ChatGPTCDPChannelAdapter:
    """Read page-visible ChatGPT chats via one explicitly configured CDP MCP sidecar."""

    channel = "chatgpt"

    def __init__(
        self, store: SQLiteUserIOStore, service: UserIOService, user_id: str,
        *, client: ChatGPTCDPMcpClient | Any | None = None,
    ) -> None:
        self._store, self._service, self._user_id = store, service, user_id
        self._client = client or _configured_chatgpt_cdp_client()

    def list(self, *, limit: int = 100) -> list[dict[str, Any]]:
        result = self._client.call("list_chats", {"view": "recent", "limit": max(1, min(limit, 100))})
        chats = result.get("chats")
        if not isinstance(chats, list):
            raise RuntimeError("chatgpt-cdp-mcp returned chats in an invalid format")
        return [self._chat_summary(chat, evaluator=store_read_evaluator(self._store))
                for chat in chats if isinstance(chat, Mapping)]

    def read(self, *, chat_id: str | None = None, message_id: str | None = None) -> dict[str, Any]:
        if bool(chat_id) == bool(message_id):
            raise ValueError("provide exactly one of chat_id or message_id")
        if message_id:
            raise AdapterNotSupported("ChatGPT CDP adapter reads chats, not individual messages")
        result = self._client.call("export_chat", {"chatRef": chat_id, "format": "json"})
        content = result.get("content")
        if not isinstance(content, str):
            raise RuntimeError("chatgpt-cdp-mcp returned an export without content")
        chat = json.loads(content)
        if not isinstance(chat, dict):
            raise RuntimeError("chatgpt-cdp-mcp returned an invalid chat export")
        return {"chat": chat}

    def send(self, *, chat_id: str, text: str) -> ReplyDraft:
        data = self.read(chat_id=chat_id)
        return _chatgpt_stage_draft(
            service=self._service, user_id=self._user_id,
            chat_ref=chat_id, chat=data["chat"], text=text,
        )

    def download(self, *, file_ref: str) -> ChannelFile:
        del file_ref
        raise AdapterNotSupported("not supported by adapter")


    @classmethod
    def _chat_summary(cls, chat: Mapping[str, Any], *, evaluator=None) -> dict[str, Any]:
        return _read_chat_summary(chat.get("chatRef"), cls.channel, str(chat.get("title") or "ChatGPT"),
            str(chat.get("preview") or ""), bool(chat.get("unread", False)),
            error="chatgpt-cdp-mcp returned a chat without chatRef", evaluator=evaluator)


class ChatGPTWebOutbox:
    """Deliver approved replies into ChatGPT via backend-api (server-side).

    Uses the same per-account session store as the web adapter: the session
    cookie is exchanged for an access token, then POST /backend-api/conversation
    streams the assistant response. Works without the user's browser being
    online; Cloudflare is satisfied by the Chrome TLS impersonation.
    """

    def send_reply(self, *, chat_ref: str, draft_id: str, body: str, account_ref: str = "",
                   user: str, agent_fallback: Any | None = None) -> str:
        try:
            return self._send_web(chat_ref=chat_ref, draft_id=draft_id, body=body, account_ref=account_ref, user=user)
        except RuntimeError as error:
            if agent_fallback is None or "403" not in str(error):
                raise
            accounts = _chatgpt_accounts(user)
            slug = account_ref if account_ref in accounts else next(
                (s for s in accounts if (_chatgpt_records.get((user, s)) or {}).get("agent_id")),
                next(iter(accounts)),
            )
            record = _chatgpt_records.get((user, slug)) or {}
            agent_id = str(record.get("agent_id") or "")
            if not agent_id:
                raise RuntimeError(f"account {slug!r} has no browser agent registered for delivery") from error
            from . import agent_channel
            status = agent_channel.status(user=user)
            entry = next((item for item in status.get("agents", []) if item.get("agent_id") == agent_id), None)
            if entry is None:
                raise RuntimeError("browser agent route is not registered for delivery") from error
            if entry.get("identity_conflict"):
                if entry.get("legacy_unaddressable"):
                    raise RuntimeError("browser identity conflict cannot be verified") from error
                instances = entry.get("instances")
                try:
                    target = chatgpt_sessions.resolve_agent_instance(
                        slug, agent_id, instances, user=user, challenge=uuid.uuid4().hex,
                        probe=lambda instance, nonce: agent_channel.call(
                            instance, "gpt_session_proof", {"nonce": nonce}, user=user, timeout_sec=30.0),
                    )
                except (KeyError, ValueError, RuntimeError) as probe_error:
                    raise RuntimeError("browser identity conflict cannot be verified") from probe_error
                if not target:
                    raise RuntimeError("browser identity conflict cannot be verified") from error
                agent_id = target
            result = agent_fallback(agent_id=agent_id, text=body, chat_ref=chat_ref)
            return str(result.get("assistant_id") or f"chatgpt-agent-sent:{draft_id}")

    @staticmethod
    def _read_delivery_by_message_id(user: str, slug: str, chat_ref: str,
                                     message_id: str, *, body: str = "") -> dict[str, Any]:
        """Confirm delivery only from the selected account's original history.

        Missing data or an unreadable conversation is UNKNOWN, never evidence
        that a potentially accepted POST can safely be retried.
        """
        if not chat_ref:
            return {"state": "unknown"}
        try:
            chat = _chatgpt_conversation(user, slug, chat_ref)
        except (RuntimeError, KeyError, ValueError):
            return {"state": "unknown"}
        for node in (chat.get("mapping") or {}).values():
            message = node.get("message") if isinstance(node, Mapping) else None
            if not isinstance(message, Mapping):
                continue
            if (str(message.get("id") or "") != message_id
                    or str((message.get("author") or {}).get("role") or "") != "user"):
                continue
            parts = (message.get("content") or {}).get("parts") or []
            if body and body not in [part for part in parts if isinstance(part, str)]:
                return {"state": "unknown"}
            return {"state": "delivered", "assistant_id": ""}
        return {"state": "unknown"}

    def _send_web(self, *, chat_ref: str, draft_id: str, body: str, account_ref: str = "", user: str) -> str:
        _chatgpt_require_configured(user)
        accounts = _chatgpt_accounts(user)
        if account_ref in accounts:
            slug = account_ref
        else:
            # Unknown chat refs (fresh UserIO conversations) ride the first
            # real account. A supplied ref is still verified below before any
            # mutation; an unavailable requested account is never silently
            # replaced with an empty/default account session.
            if account_ref:
                raise AdapterNotSupported(f"ChatGPT account is not registered: {account_ref}")
            slug = next(iter(accounts))
        parent = str(uuid.uuid4())
        if chat_ref:
            try:
                chat = _chatgpt_conversation(user, slug, chat_ref)
            except RuntimeError as error:
                # A transient read failure (especially 429) is not proof that
                # the caller supplied a stale chat ref. Never turn a reply
                # into a new conversation merely because history was unreadable.
                raise RuntimeError("ChatGPT original conversation could not be verified") from error
            except KeyError:
                pass  # unknown/stale chat ref: start a fresh conversation
            else:
                last = _chatgpt_last_message(chat.get("mapping") or {})
                if last:
                    parent = str(last.get("node_id") or parent)
        else:
            chat = None

        def payload_for(message_id: str) -> dict[str, Any]:
            payload: dict[str, Any] = {
                "action": "next",
                "messages": [{
                    "id": message_id,
                    "author": {"role": "user"},
                    "content": {"content_type": "text", "parts": [body]},
                }],
                "model": "auto",
                "parent_message_id": parent,
            }
            if chat is not None and chat_ref:
                payload["conversation_id"] = chat_ref
            return payload

        message_id = str(uuid.uuid4())
        conversation_payload = payload_for(message_id)
        try:
            stream = _chatgpt_raw(user, slug, "https://chatgpt.com/backend-api/conversation",
                                  bearer_needed=True, json_body=conversation_payload)
        except RuntimeError as error:
            if not _is_unknown_chatgpt_post(error):
                raise
            outcome = self._read_delivery_by_message_id(
                user, slug, chat_ref, message_id, body=body,
            ) if chat_ref else {"state": "unknown"}
            if outcome.get("state") == "delivered":
                return str(outcome.get("assistant_id") or f"chatgpt-sent:{draft_id}")
            if outcome.get("state") != "absent":
                raise RuntimeError("ChatGPT delivery outcome unknown; refusing to retry") from error
            # The selected account history has proved absence for the exact
            # original message id. One corrected attempt is now safe; it keeps
            # the same chat and parent but uses a fresh id to distinguish it.
            message_id = str(uuid.uuid4())
            conversation_payload = payload_for(message_id)
            stream = _chatgpt_raw(user, slug, "https://chatgpt.com/backend-api/conversation",
                                  bearer_needed=True, json_body=conversation_payload)
        assistant_id = ""
        for line in stream.splitlines():
            line = line.strip()
            if not line.startswith("data: ") or line == "data: [DONE]":
                continue
            try:
                event = json.loads(line[len("data: "):])
            except json.JSONDecodeError:
                continue
            message = event.get("message") if isinstance(event, dict) else None
            if not isinstance(message, Mapping):
                continue
            if (message.get("author") or {}).get("role") == "assistant":
                assistant_id = str(message.get("id") or assistant_id)
        return assistant_id or f"chatgpt-sent:{draft_id}"

class ChatGPTWebChannelAdapter:
    """Read ChatGPT chats headlessly for every registered account.

    Account sessions (``__Secure-next-auth.session-token`` cookies exported by
    the browser extension) live in the chatgpt_sessions store; the env var
    USERIO_CHATGPT_SESSION_FILE keeps working as a legacy single account. The
    session cookie is exchanged for a ~10-day ``accessToken`` at
    ``/api/auth/session``; that token drives ``backend-api``. Requires
    ``curl_cffi`` for the Chrome TLS fingerprint: Cloudflare rejects plain
    urllib clients.
    """

    channel = "chatgpt"
    SESSION_ENV = "USERIO_CHATGPT_SESSION_FILE"

    def __init__(
        self, store: SQLiteUserIOStore, service: UserIOService, user_id: str,
        *, session_file: str | None = None, client_factory: Any | None = None,
    ) -> None:
        self._store, self._service, self._user_id = store, service, user_id
        principal = store.user(user_id)
        if principal is None:
            raise ValueError(f"unknown UserIO user: {user_id}")
        self._username = principal.username
        self._session_file = session_file or os.environ.get(self.SESSION_ENV, "")
        self._client_factory = client_factory
        if client_factory is not None:
            _chatgpt_client_factories[self._username] = client_factory
            for key in [key for key in _chatgpt_clients if key[0] == self._username]:
                _chatgpt_clients.pop(key, None)
                _chatgpt_client_fingerprints.pop(key, None)
                _chatgpt_tokens.pop(key, None)

    @classmethod
    def configured(cls) -> bool:
        return bool(os.environ.get(cls.SESSION_ENV, "").strip()) or any(chatgpt_sessions.SESSION_DIR.glob("*/*.json"))

    def list(self, *, limit: int = 100) -> list[dict[str, Any]]:
        _chatgpt_require_configured(self._username)
        limit = max(1, min(limit, 100))
        chats: list[dict[str, Any]] = []
        for slug in _chatgpt_accounts(self._username):
            query = urllib.parse.urlencode({
                "offset": 0, "limit": limit, "order": "updated", "is_archived": "false",
            })
            result = _chatgpt_request(self._username, slug, f"https://chatgpt.com/backend-api/conversations?{query}")
            items = result.get("items")
            if not isinstance(items, list):
                raise RuntimeError("ChatGPT returned conversations in an invalid format")
            for chat in items:
                if isinstance(chat, Mapping):
                    summary = self._chat_summary(chat, evaluator=store_read_evaluator(self._store))
                    summary["account"] = slug
                    _chatgpt_chat_accounts[(self._username, summary["id"])] = slug
                    chats.append(summary)
        return chats[:limit]

    def read(self, *, chat_id: str | None = None, message_id: str | None = None) -> dict[str, Any]:
        if bool(chat_id) == bool(message_id):
            raise ValueError("provide exactly one of chat_id or message_id")
        if message_id:
            raise AdapterNotSupported("ChatGPT web adapter reads chats, not individual messages")
        _chatgpt_require_configured(self._username)
        slug = _chatgpt_resolve_account(self._username, chat_id or "")
        return {"chat": _chatgpt_conversation(
            self._username, slug, chat_id or "", store_read_evaluator(self._store),
        ), "account": slug}

    def send(self, *, chat_id: str, text: str) -> ReplyDraft:
        data = self.read(chat_id=chat_id)
        return _chatgpt_stage_draft(
            service=self._service, user_id=self._user_id,
            chat_ref=chat_id, chat=data["chat"], text=text,
            account_ref=str(data.get("account") or ""),
        )

    def download(self, *, file_ref: str) -> ChannelFile:
        del file_ref
        raise AdapterNotSupported("not supported by adapter")


    @classmethod
    def _chat_summary(cls, chat: Mapping[str, Any], *, evaluator=None) -> dict[str, Any]:
        return _read_chat_summary(chat.get("id"), cls.channel, str(chat.get("title") or "ChatGPT"), "", 0,
            error="ChatGPT returned a chat without valid chat identity", evaluator=evaluator)


# --- shared multi-account plumbing (adapter + outbox) ------------------------

def _chatgpt_require_configured(user: str, soft: bool = False) -> bool:
    if _chatgpt_accounts(user):
        return True
    if soft:
        return False
    raise AdapterNotSupported(
        "ChatGPT web adapter is not configured: no account sessions. "
        "Register one via the browser extension (gpt_register) or set "
        f"{ChatGPTWebChannelAdapter.SESSION_ENV}"
    )


def _chatgpt_user_agent(user: str, slug: str) -> str:
    """Exported browser UA when available: cf_clearance is UA-bound."""
    record = _chatgpt_records.get((user, slug))
    return str(record.get("user_agent") or "") if record else ""


def _chatgpt_accounts(user: str) -> dict[str, list[dict]]:
    """slug -> ordered session cookie chunks; env legacy account first."""
    accounts: dict[str, list[dict]] = {}
    legacy = os.environ.get(ChatGPTWebChannelAdapter.SESSION_ENV, "").strip()
    if legacy:
        try:
            state = json.loads(Path(legacy).read_text(encoding="utf-8"))
        except FileNotFoundError as error:
            raise AdapterNotSupported(f"ChatGPT session file is missing: {legacy}") from error
        except json.JSONDecodeError as error:
            raise AdapterNotSupported(f"ChatGPT session file is not valid JSON: {legacy}") from error
        except OSError as error:
            raise AdapterNotSupported(f"ChatGPT session file cannot be read: {legacy}") from error
        token = str(state.get("session_token") or state.get("sessionToken") or "").strip()
        if token:
            accounts["default"] = [
                {"name": "__Secure-next-auth.session-token", "value": token},
            ]
    for record in chatgpt_sessions.list_sessions(user=user):
        try:
            full = chatgpt_sessions.load_session(record["slug"], user=user)
            _chatgpt_records[(user, record["slug"])] = full
            accounts[record["slug"]] = full["cookie_chunks"]
        except (KeyError, RuntimeError):
            continue
    return accounts


def _chatgpt_client(user: str, slug: str) -> Any:
    key = (user, slug)
    chunks = _chatgpt_accounts(user)[slug]
    fingerprint = tuple((str(c.get("name") or ""), str(c.get("value") or "")) for c in chunks)
    client = _chatgpt_clients.get(key)
    if client is not None and _chatgpt_client_fingerprints.get(key) == fingerprint:
        return client
    if client is not None:
        _chatgpt_clients.pop(key, None)
        _chatgpt_tokens.pop(key, None)
    factory = _chatgpt_client_factories.get(user)
    if factory is not None:
        client = factory() if callable(factory) else factory
    else:
        try:
            from curl_cffi import requests as cffi_requests
        except ImportError as error:
            raise AdapterNotSupported(
                "curl-cffi is required for the ChatGPT web adapter; "
                "install with: pip install 'universal-userio[chatgpt]'"
            ) from error
        client = cffi_requests.Session(impersonate="chrome", timeout=60)
    for chunk in chunks:
        client.cookies.set(chunk["name"], chunk["value"], domain=".chatgpt.com")
    _chatgpt_clients[key] = client
    _chatgpt_client_fingerprints[key] = fingerprint
    return client


def _chatgpt_bearer(user: str, slug: str) -> str:
    key = (user, slug)
    token, expires = _chatgpt_tokens.get(key, ("", 0.0))
    if token and time.time() < expires:
        return token
    session = _chatgpt_request(user, slug, "https://chatgpt.com/api/auth/session", bearer_needed=False)
    token = str(session.get("accessToken") or "")
    if not token:
        raise RuntimeError(
            "ChatGPT session cookie rejected: no accessToken; re-register the session"
        )
    _chatgpt_tokens[key] = (token, time.time() + 600)
    return token


def _chatgpt_request(
    user: str, slug: str, url: str, *, bearer_needed: bool = True, json_body: dict[str, Any] | None = None,
) -> dict[str, Any]:
    text = _chatgpt_raw(user, slug, url, bearer_needed=bearer_needed, json_body=json_body)
    return json.loads(text)


def _is_unknown_chatgpt_post(error: RuntimeError) -> bool:
    """Only transport failures have an unknown mutation outcome.

    Explicit HTTP responses (including 429) are not retried here; their
    status is known and must remain visible to the caller.
    """
    return str(error).startswith("ChatGPT transport failed:")


def _chatgpt_raw(
    user: str, slug: str, url: str, *, bearer_needed: bool = True, json_body: dict[str, Any] | None = None,
) -> str:
    ua = _chatgpt_user_agent(user, slug) or (
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 "
        "(KHTML, like Gecko) Chrome/148.0.0.0 Safari/537.36"
    )
    headers = {"User-Agent": ua, "Accept": "application/json", "OAI-Language": "en-US"}
    for chunk in _chatgpt_accounts(user).get(slug, []):
        if chunk["name"] == "oai-did":
            headers["OAI-Device-Id"] = chunk["value"]
    # Cache hit means an existing, unexpired *local auth bearer* was reused.
    # It does NOT mean the conversation HTTP call was avoided.
    auth_cache_hit = False
    post_headers: dict[str, str] | None = None
    if bearer_needed:
        cached = _chatgpt_tokens.get((user, slug))
        auth_cache_hit = bool(cached and cached[0] and time.time() < cached[1])
        if json_body is None:
            headers["Authorization"] = f"Bearer {_chatgpt_bearer(user, slug)}"
        else:
            post_headers = dict(headers)
    if json_body is not None:
        headers["Content-Type"] = "application/json"
        headers["Accept"] = "text/event-stream"
    response = None
    last_error: Exception | None = None
    operation, endpoint = classify_endpoint(url, method="POST" if json_body is not None else "GET")
    attempts = 1 if json_body is not None else 3
    for attempt in range(attempts):  # Each physical attempt gets one upstream record.
        if json_body is not None and post_headers is not None:
            # A transport-unknown POST is reconciled by history before the
            # mutation is ever replayed. Obtain a bearer via a separate GET,
            # outside the POST exception classifier.
            cached_token = _chatgpt_tokens.get((user, slug))
            if cached_token and cached_token[0] and time.time() < cached_token[1]:
                post_headers["Authorization"] = f"Bearer {cached_token[0]}"
            else:
                # Session mint remains a GET and precedes the mutation. Keep
                # it outside the POST transport-unknown retry boundary.
                post_headers["Authorization"] = f"Bearer {_chatgpt_bearer(user, slug)}"
        client = _chatgpt_client(user, slug)
        started = time.perf_counter()
        try:
            response = client.post(url, headers=post_headers or headers, json=json_body) if json_body is not None \
                else client.get(url, headers=headers)
        except Exception as error:  # curl_cffi raises its own hierarchy
            last_error = error
            try:
                CHATGPT_REQUEST_TRACE.record(
                    initiator="userio_web", executor="curl_cffi", kind="upstream_http",
                    operation=operation, endpoint=endpoint, latency_ms=(time.perf_counter()-started)*1000,
                    retry_attempt=attempt, backoff_ms=1000,
                    cache_hit=auth_cache_hit)
            except Exception:
                pass  # Telemetry must never change delivery outcomes.
            if json_body is None:
                time.sleep(1)
            continue
        try:
            retry_header = getattr(getattr(response, "headers", None), "get", lambda _key: None)("Retry-After")
            CHATGPT_REQUEST_TRACE.record(
                initiator="userio_web", executor="curl_cffi", kind="upstream_http",
                operation=operation, endpoint=endpoint, status=int(response.status_code),
                latency_ms=(time.perf_counter()-started)*1000,
                retry_attempt=attempt, retry_after_s=retry_after_seconds(retry_header),
                cache_hit=auth_cache_hit)
        except Exception:
            pass  # Only local metadata; no body/headers/URLs ever logged.
        break
    if response is None:
        # Provider exceptions may embed URLs, query parameters, or header values.
        # Return the exception class only; never interpolate the raw exception.
        raise RuntimeError(
            f"ChatGPT transport failed: {type(last_error).__name__ if last_error else 'unknown'}")
    if response.status_code in (401, 403):
        _chatgpt_tokens.pop((user, slug), None)
        raise RuntimeError(
            "ChatGPT rejected the request "
            f"(HTTP {response.status_code}); the session cookie likely expired"
        )
    if response.status_code != 200:
        raise RuntimeError(f"ChatGPT returned HTTP {response.status_code} for {endpoint}")
    return response.text


def _chatgpt_project_body(parts, *, evaluator=None) -> str:
    """Present only decoded message parts, not the provider mapping or identity."""
    if evaluator is None:
        # REMOVE_AFTER 2027-03-31: retain explicit Python read rollback until
        # the compiled ChatGPT body projection has accepted parity.
        return " ".join(
            part if isinstance(part, str) else f"[{part.get('content_type')}]" for part in parts
        ).strip()[:8000]

    fields = [
        {"text": part} if isinstance(part, str)
        else {"content_type": f"{part.get('content_type')}"}
        for part in parts
    ]
    text = evaluate_result(evaluator, "chatgpt.project_body", {"parts": fields})
    if type(text) is not str or len(text) > 8000:
        raise CoreBindingError()
    return text


def _chatgpt_conversation(user: str, slug: str, chat_id: str, evaluator=None) -> dict[str, Any]:
    raw = _chatgpt_request(user, slug, f"https://chatgpt.com/backend-api/conversation/{urllib.parse.quote(chat_id)}")
    if not isinstance(raw, dict):
        raise RuntimeError("ChatGPT returned an invalid conversation export")
    mapping = raw.get("mapping")
    messages: list[dict[str, Any]] = []
    if isinstance(mapping, dict):
        for node_id, node in mapping.items():
            if not isinstance(node, Mapping):
                continue
            message = node.get("message")
            if not isinstance(message, Mapping):
                continue
            role = str((message.get("author") or {}).get("role") or "")
            if role == "system":
                continue
            created = float(message.get("create_time") or 0)
            parts = (message.get("content") or {}).get("parts") or []
            text = _chatgpt_project_body(parts, evaluator=evaluator)
            if text:
                messages.append({
                    "role": role, "text": text, "created_at": created, "node_id": str(node_id),
                })
    messages.sort(key=lambda m: m["created_at"])
    return {
        "id": chat_id or str(raw.get("conversation_id") or ""),
        "title": str(raw.get("title") or "ChatGPT"),
        "messages": messages,
        "mapping": mapping if isinstance(mapping, dict) else {},
    }


def _chatgpt_last_message(mapping: Mapping[str, Any]) -> dict[str, Any]:
    """Latest non-system node with a node id, for parent_message_id anchoring."""
    best: dict[str, Any] = {}
    best_created = -1.0
    for node_id, node in mapping.items():
        if not isinstance(node, Mapping):
            continue
        message = node.get("message")
        if not isinstance(message, Mapping):
            continue
        role = str((message.get("author") or {}).get("role") or "")
        if role == "system":
            continue
        created = float(message.get("create_time") or 0)
        if created >= best_created:
            best_created = created
            best = {"node_id": str(node_id), "role": role, "created_at": created}
    return best


def _chatgpt_resolve_account(user: str, chat_id: str) -> str:
    """Pick the account holding a chat: cache first, then probe each account."""
    cached = _chatgpt_chat_accounts.get((user, chat_id))
    if cached and cached in _chatgpt_accounts(user):
        return cached
    errors: list[str] = []
    for slug in _chatgpt_accounts(user):
        try:
            _chatgpt_request(user, slug, f"https://chatgpt.com/backend-api/conversation/{urllib.parse.quote(chat_id)}")
            _chatgpt_chat_accounts[(user, chat_id)] = slug
            return slug
        except RuntimeError as error:
            errors.append(f"{slug}: {error}")
    raise KeyError(f"no ChatGPT account holds chat {chat_id!r}; tried: {'; '.join(errors)}")


_chatgpt_clients: dict[tuple[str, str], Any] = {}
_chatgpt_client_fingerprints: dict[tuple[str, str], tuple[tuple[str, str], ...]] = {}
_chatgpt_client_factories: dict[str, Any] = {}
_chatgpt_records: dict[tuple[str, str], dict] = {}
_chatgpt_tokens: dict[tuple[str, str], tuple[str, float]] = {}
_chatgpt_chat_accounts: dict[tuple[str, str], str] = {}

# Provider-facing compatibility names; all expose the same four-method contract.
GmailChannelAdapter = MailChannelAdapter


# REMOVE_AFTER 2027-01-24: retire UnifiedChannels provider-name dispatch (including _types and download);
# route HTTP/stdio/scoped channel tools through the account Capability/ConnectorRegistry contract.
# Keep provider adapters as registered implementations; do not remove stored history or media projection.
class UnifiedChannels(StoredChannelAdapter):
    """Resolve all current provider wrappers behind one four-method interface."""

    _types = {
        "mail": MailChannelAdapter,
        "gmail": MailChannelAdapter,
        "email": MailChannelAdapter,
        "telegram": TelegramChannelAdapter,
        "whatsapp": WhatsAppChannelAdapter,
        "matrix": MatrixChannelAdapter,
        "vk": VKChannelAdapter,
        "sms": AndroidSmsChannelAdapter,
        "max": MaxChannelAdapter,
        "yandex": YandexChannelAdapter,
        "dion": DionChannelAdapter,
        "chatgpt": ChatGPTCDPChannelAdapter,
    }

    def adapter(self, channel: str | None) -> StoredChannelAdapter:
        if not channel:
            return self
        name = channel.strip().lower()
        if name == "chatgpt" and ChatGPTWebChannelAdapter.configured():
            return ChatGPTWebChannelAdapter(self._store, self._service, self._user_id)
        adapter_type = self._types.get(name)
        if adapter_type is None:
            raise ValueError("unknown channel")
        return adapter_type(self._store, self._service, self._user_id)

    def download(self, *, file_ref: str, attachment_index: int = 0,
                 max_bytes: int | None = None) -> ChannelFile:
        channel, separator, provider_ref = file_ref.partition(":")
        if separator and channel in self._types:
            adapter = self.adapter(channel)
            if channel in {"telegram", "dion"}:
                return adapter.download(file_ref=provider_ref, attachment_index=attachment_index,
                                        max_bytes=max_bytes)
            if channel == "max":
                return adapter.download(file_ref=provider_ref, attachment_index=attachment_index)
            if attachment_index != 0:
                raise ValueError("invalid_attachment_index")
            return adapter.download(file_ref=provider_ref)
        raise AdapterNotSupported("not supported by adapter")


def _public_channel(source: str) -> str:
    if source in {"mail", "email", "gmail"} or source.startswith(("gmail:", "email:")):
        return "mail"
    return "matrix" if source.startswith("matrix:") else source
