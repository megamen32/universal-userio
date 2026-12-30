"""SMS channel adapter over the Android SMS Gateway (spec Phase 5).

Wraps the low-level :class:`~universal_userio.channels.sms_gateway.AndroidSmsGatewayClient`
(inbound ``GET /v1/inbound``, send ``POST /v1/messages``) in the universal
Channel shape.  The gateway reports command acceptance by Android, not carrier
delivery.
"""

from __future__ import annotations

import asyncio
import os
from collections.abc import Mapping

from userio_adapter_sdk import (
    AdapterNotSupported,
    ChatMessage,
    ChatRef,
    ChatSummary,
    MessageRef,
    stable_ref_id,
)


def _peer(chat: ChatRef) -> str:
    return str(getattr(chat, "id", chat)).lstrip("+")


def _row_sender(row) -> str:
    return str(getattr(row, "sender", "") or "").lstrip("+")


_CONFIGURED_PROJECTION = object()


def _native_sms_chat_summaries(rows, evaluator) -> list[ChatSummary]:
    """Project the existing decoded page, without accessing the provider."""
    from universal_userio.rust_core_binding import CoreBindingError, evaluate_result

    # Keep the existing peer normalization; only the summary projection moves.
    senders = [_row_sender(row) for row in rows]
    result = evaluate_result(evaluator, "adapter.sms.list_chats", {"senders": senders})
    expected_ids = list(dict.fromkeys(sender for sender in senders if sender))
    if type(result) is not list or len(result) != len(expected_ids):
        raise CoreBindingError()
    for summary, expected_id in zip(result, expected_ids):
        if (type(summary) is not dict
                or set(summary) != {"id", "title", "username", "kind", "unread_count"}
                or type(summary["id"]) is not str or summary["id"] != expected_id
                or summary["title"] != expected_id or summary["username"] is not None
                or summary["kind"] != "dm" or type(summary["unread_count"]) is not int
                or summary["unread_count"] != 0):
            raise CoreBindingError()
    return [ChatSummary(**summary) for summary in result]


def _native_sms_message(sender, display_id, body, received_at, evaluator) -> ChatMessage:
    from datetime import datetime, timezone
    from universal_userio.rust_core_binding import CoreBindingError, evaluate_result

    result = evaluate_result(evaluator, "adapter.sms.project_message", {
        "sender": sender, "id": display_id, "body": body, "received_at": received_at})
    absent = {"media_type", "filename", "caption", "reply_to_msg_id",
              "provider_message_id", "provider_reply_to_message_id"}
    expected = absent | {"chat_id", "id", "text", "sender_id", "date", "buttons", "out"}
    if (type(result) is not dict or set(result) != expected
            or result["chat_id"] != sender or result["sender_id"] != sender
            or type(result["id"]) is not int or result["id"] != display_id
            or result["text"] != body or result["out"] is not False
            or result["buttons"] != [] or any(result[k] is not None for k in absent)):
        raise CoreBindingError()
    raw_date = result["date"]
    if received_at == 0:
        if raw_date is not None:
            raise CoreBindingError()
        date = None
    else:
        if type(raw_date) is not str:
            raise CoreBindingError()
        try:
            date = datetime.fromisoformat(raw_date)
        except ValueError:
            raise CoreBindingError() from None
        if date.tzinfo != timezone.utc or date.isoformat() != raw_date:
            raise CoreBindingError()
    return ChatMessage(**{**result, "date": date})


class AndroidSmsChannel:
    """Universal SMS channel backed by one Android SMS Gateway instance."""

    platform = "sms"
    capabilities = frozenset({"read", "send"})

    def __init__(self, client: object, *, projection_evaluator=_CONFIGURED_PROJECTION) -> None:
        self._client = client
        self._projection_evaluator = projection_evaluator

    @classmethod
    def from_env(cls, env: Mapping[str, str] | None = None) -> "AndroidSmsChannel":
        from universal_userio.channels.sms_gateway import AndroidSmsGatewayClient

        source = os.environ if env is None else env
        url = str(source.get("USERIO_SMS_GATEWAY_URL") or "").strip()
        token = str(source.get("USERIO_SMS_GATEWAY_TOKEN") or "").strip()
        if not url or not token:
            raise ValueError(
                "SMS env config incomplete; set USERIO_SMS_GATEWAY_URL and USERIO_SMS_GATEWAY_TOKEN"
            )
        return cls(AndroidSmsGatewayClient(url, token))

    def _read_projection_evaluator(self):
        if self._projection_evaluator is _CONFIGURED_PROJECTION:
            from universal_userio.rust_core_binding import configured_read_evaluator
            self._projection_evaluator = configured_read_evaluator()
        return self._projection_evaluator

    def _to_message(self, row) -> ChatMessage:
        message_id = str(getattr(row, "message_id", "") or "")
        sender = _row_sender(row)
        received_at = float(getattr(row, "received_at", 0.0) or 0.0)
        display_id = stable_ref_id(message_id)
        body = str(getattr(row, "body", "") or "")
        evaluator = self._read_projection_evaluator()
        if evaluator is not None:
            return _native_sms_message(sender, display_id, body, received_at, evaluator)
        # REMOVE_AFTER 2027-03-31: explicit Python rollback for SMS message projection.
        from datetime import datetime, timezone

        date = (
            datetime.fromtimestamp(received_at, tz=timezone.utc) if received_at else None
        )
        return ChatMessage(
            chat_id=sender,
            id=display_id,
            text=body,
            sender_id=sender,
            date=date,
            out=False,
        )

    async def list_chats(self) -> list[ChatSummary]:
        rows = await asyncio.to_thread(self._client.inbound)
        evaluator = self._read_projection_evaluator()
        if evaluator is not None:
            return _native_sms_chat_summaries(rows, evaluator)
        # REMOVE_AFTER 2027-03-31: explicit Python rollback for SMS summary projection.
        chats: dict[str, ChatSummary] = {}
        for row in rows:
            sender = _row_sender(row)
            if sender and sender not in chats:
                chats[sender] = ChatSummary(
                    id=sender, title=sender, username=None, kind="dm", unread_count=0
                )
        return list(chats.values())

    async def read_chat(self, chat: ChatRef, limit: int | None = 100) -> list[ChatMessage]:
        peer = _peer(chat)
        rows = await asyncio.to_thread(self._client.inbound)
        matching = [row for row in rows if _row_sender(row) == peer]
        return [self._to_message(row) for row in matching][: limit or 100]

    async def read_message(self, chat: ChatRef, message_id: int) -> ChatMessage | None:
        peer = _peer(chat)
        rows = await asyncio.to_thread(self._client.inbound)
        for row in rows:
            if _row_sender(row) != peer:
                continue
            if stable_ref_id(str(getattr(row, "message_id", "") or "")) == message_id:
                return self._to_message(row)
        return None

    async def send_message(
        self, chat: ChatRef, text: str, *, reply_to: int | None = None
    ) -> ChatMessage:
        peer = _peer(chat)
        receipt = await asyncio.to_thread(self._client.send, to=peer, body=text)
        return ChatMessage(
            chat_id=peer, id=stable_ref_id(str(receipt)), text=text, sender_id=None, out=True
        )

    async def acknowledge_chat(self, chat: ChatRef) -> None:
        raise AdapterNotSupported("sms channel does not support acknowledge_chat")

    async def download_media(self, chat: ChatRef, message: MessageRef):
        raise AdapterNotSupported("sms channel does not support media download")

    async def forward_message(
        self, source_chat: ChatRef, message: MessageRef, target_chat: ChatRef
    ) -> ChatMessage:
        raise AdapterNotSupported("sms channel does not support forward_message")

    async def delete_message(self, chat: ChatRef, message: MessageRef) -> bool:
        raise AdapterNotSupported("sms channel does not support delete_message")

    async def edit_message(self, chat: ChatRef, message: MessageRef, text: str) -> ChatMessage:
        raise AdapterNotSupported("sms channel does not support edit_message")

    async def react(self, chat: ChatRef, message: MessageRef, emoji: str) -> None:
        raise AdapterNotSupported("sms channel does not support react")

    def typing(self, chat: ChatRef):
        raise AdapterNotSupported("sms channel does not support typing")
