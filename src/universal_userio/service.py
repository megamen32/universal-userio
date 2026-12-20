"""Business use cases; AI proposes and approval is the only send authority."""

from __future__ import annotations

import hashlib
import inspect
import json
import logging
import os
import re
import threading
import time
import uuid
from collections.abc import Callable, Mapping, Sequence
from dataclasses import replace
from functools import partial

from .contact_keys import is_email_source, mail_address, peer_conversation_key
from .contact_start import ContactStartError
from .contracts import DeliveryNotSubmittedError, DraftGenerator, InboxMessage, OutboxClient, ReplyDraft
from .store import SQLiteUserIOStore


_LOG = logging.getLogger(__name__)
_AI_IMAGE_MIME_TYPES = {"image/png", "image/jpeg", "image/webp", "image/gif"}
_AI_IMAGE_MAX_BYTES = 2 * 1024 * 1024
_AI_IMAGE_MAX_COUNT = 4


def _outbox_reply_capable(outbox: object) -> bool:
    """Whether this delivery can carry a source-bound reply anchor.

    The connector outbox accepts the anchor explicitly. The legacy in-process
    Telethon outbox cannot, so an anchor must never be handed to it.
    """
    for candidate in (getattr(outbox, "fallback", None), outbox):
        send = getattr(candidate, "send_reply", None)
        if not callable(send):
            continue
        try:
            parameters = inspect.signature(send).parameters
        except (TypeError, ValueError):
            continue
        if "reply_to" in parameters:
            return True
    return False


class DeliveryUnavailableError(ValueError):
    """The configured source intentionally has no outbound delivery capability.

    ``code`` is the stable machine-readable reason. A consumer must branch on
    it instead of on the localized message text.
    """

    def __init__(self, message: str, *, code: str = "delivery_unavailable") -> None:
        super().__init__(message)
        self.code = code


# The provider stamps its own clock on a message; the claim time is the local
# clock. The margin keeps a small skew from turning an absent message into a
# false conclusion in either direction.
_PROVIDER_CLOCK_TOLERANCE = 300.0


class UserIOService:
    def __init__(
        self, store: SQLiteUserIOStore, generator: DraftGenerator, outbox: OutboxClient,
        *, sms_gateway: object | None = None, sms_user_id: str = "", sms_route_id: str = "sms",
        sms_manual_approve: bool = False,
        max_client: object | None = None, max_user_id: str = "", max_route_id: str = "max",
        max_manual_approve: bool = False,
        gmail_outbox: object | None = None,
        chatgpt_outbox: object | None = None,
        telegram_outbox: object | None = None,
        whatsapp_outbox: object | None = None,
        draft_notifier: object | None = None,
        demo_outbox: object | None = None,
        draft_notification_delay_seconds: float = 5.0,
        ai_image_loader: Callable[..., object | None] | None = None,
        task_catalog_origin: object | None = None,
        task_contact_provider_resolvers: dict[str, object] | None = None,
    ) -> None:
        self._store = store
        from .connector_contract import ConnectorRegistry
        from .adapters import MatrixChannelAdapter, WhatsAppChannelAdapter, MaxChannelAdapter
        from .stored_connector import StoredConnector
        from .matrix_connector import MatrixStoredConnector
        from .whatsapp_connector import WhatsAppReplyConnector
        from .max_connector import MaxReplyConnector
        from .dion_history_connector import DionHistoryConnector
        from .vk_history_connector import VKHistoryConnector
        from .vk_reply_connector import VKReplyConnector
        from .yandex_reply_connector import YandexReplyConnector
        from .gmail_reply_connector import GmailReplyConnector
        from .chatgpt_reply_connector import ChatGPTReplyConnector
        from .sms_reply_connector import SMSReplyConnector
        from .dion_reply_connector import DionReplyConnector
        factories = {
            'matrix': lambda user, account: StoredConnector(store, self, user, account, 'matrix', MatrixChannelAdapter),
            'matrix-reply': lambda user, account: MatrixStoredConnector(store, self, user, account, 'matrix', MatrixChannelAdapter),
            'whatsapp': lambda user, account: StoredConnector(store, self, user, account, 'whatsapp', WhatsAppChannelAdapter),
            'whatsapp-reply': lambda user, account: WhatsAppReplyConnector(store, self, user, account, 'whatsapp', WhatsAppChannelAdapter),
            'max-reply': lambda user, account: MaxReplyConnector(store, self, user, account, 'max', MaxChannelAdapter),
            'dion-history': lambda user, account: DionHistoryConnector(store, self, user, account),
            'vk-history': lambda user, account: VKHistoryConnector(store, self, user, account),
            'vk-reply': lambda user, account: VKReplyConnector(store, self, user, account),
            'yandex-reply': lambda user, account: YandexReplyConnector(store, self, user, account),
            'gmail-reply': lambda user, account: GmailReplyConnector(store, self, user, account),
            'chatgpt-reply': lambda user, account: ChatGPTReplyConnector(store, self, user, account),
            'sms-reply': lambda user, account: SMSReplyConnector(store, self, user, account),
            'dion-reply': lambda user, account: DionReplyConnector(store, self, user, account),
        }
        self.connector_registry = ConnectorRegistry.from_environment(factories)
        self.connector_registry.http_file_send_policies = {
            'telegram': lambda user, ref, conversation: 'messenger' if ref and any(
                a['id'] == ref and a['provider'] == 'telegram' for a in store.accounts(user_id=user)) else None,
        }
        from .messenger_vk import VKMessengerProvider
        from .messenger_dion import DionMessengerProvider
        def max_messenger(user, ref):
            from .messenger_max import PersonalMaxMessengerProvider
            return PersonalMaxMessengerProvider(self, ref, user)
        self.connector_registry.local_messenger_factories = {
            'max': lambda user, ref, record, injected: max_messenger(user, ref)
                if record['enabled'] and str(record['credential_ref']).startswith('connector:') else injected,
            'vk': lambda user, ref, record, injected: injected or VKMessengerProvider(self, ref, user)
                if ref.startswith('vk:') and record['enabled'] and str(record['credential_ref']).startswith('connector:') else injected,
            'dion': lambda user, ref, record, injected: injected or DionMessengerProvider(self, ref, user)
                if record['enabled'] and str(record['credential_ref']).startswith('connector:') else injected,
        }
        self.connector_registry.local_history_factories = {
            'max': lambda user, account, record: factories['max-reply'](user, account)
                if (str(record.get('credential_ref') or '').startswith('connector:')
                    or account == 'max' and user == max_user_id and max_client is not None) else None,
            'vk': lambda user, account, record: factories['vk-history'](user, account)
                if account.startswith('vk:') and str(record.get('credential_ref') or '').startswith('connector:') else None,
            'telegram': lambda user, account, record: self._relay_history_binding(user, account),
        }
        from .http_media_adapters import LocalMedia, RAW, METADATA
        self.connector_registry.local_media_factories = {
            name: (lambda user, account, name=name: LocalMedia(self, user, RAW[name], METADATA[name],
                metadata_without_attachments=name == 'telegram', registered_metadata=name != 'telegram'))
            for name in RAW
        }
        self.connector_draft_defaults = {'max': factories['max-reply'], 'matrix': factories['matrix-reply'],
                                         'vk': factories['vk-reply'], 'yandex': factories['yandex-reply'],
                                         'gmail': factories['gmail-reply'], 'chatgpt': factories['chatgpt-reply'],
                                         'sms': factories['sms-reply']}
        self._generator = generator
        self._outbox = outbox
        self._user_generators: dict[str, object] = {}
        self.sms_gateway, self.sms_user_id, self.sms_route_id = sms_gateway, sms_user_id, sms_route_id
        self.sms_manual_approve = bool(sms_manual_approve)
        self.max_client, self.max_user_id, self.max_route_id = max_client, max_user_id, max_route_id
        self.max_manual_approve = bool(max_manual_approve)
        self.gmail_outbox = gmail_outbox
        self.chatgpt_outbox = chatgpt_outbox
        self.telegram_outbox = telegram_outbox
        self.whatsapp_outbox = whatsapp_outbox
        self.draft_notifier = draft_notifier
        self.demo_outbox = demo_outbox
        self.draft_notification_delay_seconds = max(0.0, float(draft_notification_delay_seconds))
        self._ai_image_loader = ai_image_loader or self._download_ai_image
        self._inbound_listeners: list[object] = []
        self._manual_send_lock = threading.Lock()
        self.messenger_providers: dict[str, object] = {}
        from .contact_start import ContactStarter
        self.contact_starter = ContactStarter(store, self)
        from .task_contact_qualification import TaskContactQualification
        self._task_contact_qualification = TaskContactQualification(
            store, self, catalog_origin=task_catalog_origin,
            provider_resolvers=task_contact_provider_resolvers,
        )
        self._max_owned_lock=threading.RLock()
        self._max_owned_clients={}
        if self.max_client is not None:
            from .messenger_max import MaxMessengerProvider
            self.messenger_providers['max'] = MaxMessengerProvider(self)

        # A single dispatcher hook per service; independent of AI triage.
        from .auto_replies import AutoReplyRules
        self.auto_reply_rules = AutoReplyRules(self)
        self.add_inbound_listener(self.auto_reply_rules.on_inbound)

    def qualify_task_contact(
        self, *, issuer, task_id: str, actor_id: str,
        contact_ref: str, account_ref: str,
    ) -> dict[str, object]:
        """Internal-only first-contact path; intentionally absent from MCP/HTTP."""
        return self._task_contact_qualification.qualify(
            issuer=issuer, task_id=task_id, actor_id=actor_id,
            contact_ref=contact_ref, account_ref=account_ref,
        )

    def _approve_task_mandated_draft(
        self, *, principal, operation_id: str, draft_id: str,
    ) -> ReplyDraft:
        """Internal mandate send through the existing claim/provider/receipt path.

        This method is deliberately not registered on any public UserIO route.
        Normal per-operation approval remains in ``approve`` unchanged.
        """
        from .task_mandate_outbox import TaskMandateOutbox
        return TaskMandateOutbox(
            self._store, self, self._task_contact_qualification,
        ).approve(principal=principal, operation_id=operation_id, draft_id=draft_id)

    def _download_ai_image(
        self, *, source: str, message_id: str,
        attachment: dict[str, object], user_id: str,
    ) -> object | None:
        """Load one image through the account-scoped channel adapter.

        Provider URLs and references remain inside the adapter boundary.  The
        AI receives only validated bytes added by ``_hydrate_ai_images``.
        """
        from .adapters import TelegramChannelAdapter, WhatsAppChannelAdapter, MaxChannelAdapter
        from .channels.core import AdapterNotSupported

        key = source.split(":", 1)[0]
        adapters = {
            "telegram": TelegramChannelAdapter,
            "whatsapp": WhatsAppChannelAdapter,
            "max": MaxChannelAdapter,
        }
        adapter_type = adapters.get(key)
        if adapter_type is None:
            return None
        file_ref = message_id
        try:
            adapter = adapter_type(self._store, self, user_id)
            bounded = getattr(adapter, "download_for_ai", None)
            if not callable(bounded):
                return None
            kwargs = {"attachment_idx": int(attachment.get("idx") or 0)} if key == "max" else {}
            return bounded(file_ref=file_ref, max_bytes=_AI_IMAGE_MAX_BYTES, **kwargs)
        except (AdapterNotSupported, KeyError, ValueError, OSError):
            return None

    def _hydrate_ai_images(
        self, entries: Sequence[dict[str, object]], *, user_id: str,
        image_budget: list[int] | None = None,
    ) -> list[dict[str, object]]:
        """Attach bounded image bytes ephemerally; never persist provider URLs."""
        if image_budget is not None and (
            len(image_budget) != 1 or type(image_budget[0]) is not int
        ):
            raise ValueError("image_budget must be a one-item integer list")
        remaining = (
            max(0, min(_AI_IMAGE_MAX_COUNT, image_budget[0]))
            if image_budget is not None else _AI_IMAGE_MAX_COUNT
        )
        hydrated: list[dict[str, object]] = []
        for raw in entries:
            entry = dict(raw)
            safe_attachments: list[dict[str, object]] = []
            attachments = raw.get("attachments")
            if isinstance(attachments, (list, tuple)):
                for item in attachments[:8]:
                    if not isinstance(item, dict):
                        continue
                    safe = {
                        key: item[key]
                        for key in ("kind", "content_type", "mime_type", "size", "transcript")
                        if item.get(key) is not None
                    }
                    mime = str(
                        item.get("content_type") or item.get("mime_type") or ""
                    ).split(";", 1)[0].strip().lower()
                    kind = str(item.get("kind") or "").strip().lower()
                    declared_image = mime in _AI_IMAGE_MIME_TYPES or kind in {
                        "image", "photo", "picture", "sticker",
                    }
                    declared_size = item.get("size")
                    if (
                        remaining > 0 and declared_image
                        and (not isinstance(declared_size, int)
                             or 0 <= declared_size <= _AI_IMAGE_MAX_BYTES)
                    ):
                        # Bound provider fetch attempts, not only successfully
                        # decoded images. Broken historic refs must not turn a
                        # summary refresh into an unbounded bridge fan-out.
                        remaining -= 1
                        if image_budget is not None:
                            image_budget[0] = remaining
                        file = self._ai_image_loader(
                            source=str(raw.get("source") or ""),
                            message_id=str(raw.get("message_id") or ""),
                            attachment=item, user_id=user_id,
                        )
                        data = getattr(file, "data", None)
                        actual_mime = str(getattr(file, "content_type", "") or "").split(
                            ";", 1,
                        )[0].strip().lower()
                        if (
                            isinstance(data, bytes) and data
                            and len(data) <= _AI_IMAGE_MAX_BYTES
                            and actual_mime in _AI_IMAGE_MIME_TYPES
                        ):
                            safe["content_type"] = actual_mime
                            safe["image_bytes"] = data
                            safe["context_message_id"] = str(raw.get("message_id") or "")[:256]
                    if declared_image and "image_bytes" not in safe:
                        # Do not claim vision support when the account-scoped
                        # adapter could not provide bounded pixels.
                        safe.pop("kind", None)
                        safe.pop("content_type", None)
                        safe.pop("mime_type", None)
                        safe["unavailable_kind"] = kind or "image"
                        safe["image_available"] = False
                    if safe:
                        safe_attachments.append(safe)
            if safe_attachments:
                entry["attachments"] = safe_attachments
            else:
                entry.pop("attachments", None)
            hydrated.append(entry)
        return hydrated

    @staticmethod
    def conversation_id(message: InboxMessage, *, user_id: str = "") -> str:
        key = f"{user_id}\0{message.conversation_key}" if user_id else message.conversation_key
        return "conv_" + hashlib.sha256(key.encode()).hexdigest()[:24]

    def receive(self, message: InboxMessage, *, route_id: str, user_id: str | None = None,
                account_ref: str = "", passive: bool = False) -> tuple[str, bool]:
        user_id = self._store.default_user_id if user_id is None else user_id
        native_sms = message.source=='sms' and any(a['id']==account_ref and a.get('credential_ref')=='sms-native:default' for a in self._store.accounts(user_id=user_id))
        if native_sms:
            from .channels.sms_gateway import sms_address
            message=replace(message,sender=sms_address(message.sender))
        if message.outbox_receipt:
            # Keep the native candidate through an in-flight approval race.
            # The stored view exposes it only after exact approval validation.
            if not native_sms or message.direction!='outgoing':
                message=replace(message,outbox_receipt='')
        if message.source == 'sms' and account_ref.startswith('sms:') and not native_sms:
            if not message.message_id.startswith(account_ref+'|'):
                message = replace(message,message_id=account_ref+'|'+message.message_id)
        if message.source == "telegram":
            raw_ref = message.message_id.rsplit("|", 1)[-1]
            peer_id = message.peer_id or raw_ref.split(":", 1)[0]
            if account_ref:
                if not message.message_id.startswith(f"{account_ref}|"):
                    message = replace(message, message_id=f"{account_ref}|{message.message_id}")
                if not message.peer_id:
                    message = replace(message, peer_id=peer_id)
        if message.source == "phone" and account_ref:
            conversation_key = (f"phone:{account_ref}:{message.peer_id}"
                if re.fullmatch(r"phone:v1:[0-9a-f]{64}", message.peer_id)
                else f"phone:{account_ref}:call:{message.sender}")
        else:
            conversation_key = peer_conversation_key(
                message.source, account_ref, message.peer_id, message.sender, native_sms=native_sms)
        conversation_id = self._store.conversation_id_for_key(
            conversation_key, user_id=user_id,
            account_ref=account_ref if message.source == 'phone' and account_ref else None,
        )
        if conversation_id is None and is_email_source(message.source):
            # A contact we wrote to first answers under the whole From header,
            # so the bare address keeps that reply inside the chat we opened.
            conversation_id = self._store.conversation_id_for_contact_address(
                mail_address(message.sender), user_id=user_id)
        if conversation_id is None and message.source == 'phone' and account_ref and not message.peer_id:
            conversation_id = self._store.conversation_id_for_key(
                message.conversation_key, user_id=user_id, account_ref=account_ref)
        conversation_id = conversation_id or "conv_" + hashlib.sha256(f"{user_id}\0{conversation_key}".encode()).hexdigest()[:24]
        policy = self._store.policy_for(message, fallback_route_id=route_id, user_id=user_id)
        if not self._store.route_allowed(
            user_id=user_id, source=message.source, route_id=policy.route_id
        ):
            raise ValueError("route is not assigned to user")
        accepted = self._store.ingest(
            message, conversation_id=conversation_id, policy=policy, user_id=user_id,
            conversation_key=conversation_key, account_ref=account_ref, passive=passive,
        )
        if (not passive and accepted and message.direction == "incoming" and not message.reconciliation
                and not self._store.account_ai_disabled(account_ref, user_id=user_id)):
            for listener in tuple(self._inbound_listeners):
                listener(user_id, conversation_id, message)
        return conversation_id, accepted

    def task_reply_association_for_message(
        self, *, conversation_id: str, message_id: str,
        user_id: str | None = None,
    ) -> dict[str, object] | None:
        """Resolve only an exact canonical inbound reply for this UserIO user.

        This read-side projection reuses the existing Store and U53 resolver;
        it performs no provider I/O or write and does not change send authority.
        """
        user = user_id
        conversation = self._store.conversation_identity(conversation_id, user_id=user)
        if conversation is None:
            return None
        provider = str(conversation.get("source") or "").lower()
        try:
            current = self._store.message(
                message_id, source=provider, user_id=user,
            )
        except ValueError:
            return {"status": "denied", "reason": "canonical_message_ambiguous"}
        if (current is None or str(current.get("conversation_id") or "") != str(conversation["id"])
                or str(current.get("direction") or "") != "incoming"
                or not str(current.get("provider_reply_to") or "").strip()):
            return None

        from .task_reply_association import (
            InboundMessageKey, TaskReplyAssociation, UserIOStoreTaskReplyReaders,
        )
        key = InboundMessageKey(
            provider=provider, account_ref=str(conversation.get("account_ref") or ""),
            conversation_id=str(conversation["id"]), message_id=str(current["message_id"]),
        )
        try:
            result = TaskReplyAssociation(UserIOStoreTaskReplyReaders(
                self._store, user_id=user,
            )).resolve(key)
        except ValueError:
            # Keep the ordinary message readable while treating inconsistent
            # canonical provenance as a non-link. Never infer a nearby match.
            return {"status": "denied", "reason": "canonical_store_conflict"}
        return {
            name: value for name, value in {
                "status": result.status,
                "reason": result.reason,
                "task_id": result.task_id,
                "operation_id": result.operation_id,
                "contact_id": result.contact_id,
                "source_namespace": result.source_namespace,
                "source_id": result.source_id,
                "provider_message_id": result.provider_message_id,
            }.items() if value is not None
        }

    def _chatgpt_agent_fallback(self, *, agent_id: str, text: str, chat_ref: str,
                                user: str) -> dict:
        """Deliver through this user's real browser when the server POST is blocked.

        The agent queue is keyed by (user, agent_id): addressing it with any
        identity other than the sending principal would hand the command to
        a different user's browser when both registered the same agent id.
        """
        from . import agent_channel
        return agent_channel.call(
            agent_id, "gpt_send", {"text": text, "chat_ref": chat_ref},
            user=user, timeout_sec=115.0,
        )

    def add_inbound_listener(self, listener: object) -> None:
        self._inbound_listeners.append(listener)

    @staticmethod
    def _deterministic_triage_override(
        event: dict[str, object], chat: dict[str, object],
    ) -> str | None:
        reason = str(chat.get("reason") or "").casefold()
        if any(marker in reason for marker in ("vip", "важный контакт", "приоритетный контакт")):
            return "vip_chat"
        body = str(event.get("body") or "").casefold()
        safety_patterns = (
            r"\b(?:срочно|немедленно|экстренно|urgent|emergency)\b",
            r"\b(?:взлом|утечк\w*|мошеннич\w*|fraud|breach|hacked)\b",
            r"\b(?:суд|полици\w*|скорую|пожар|угроз\w*)\b",
            r"\b(?:оплат\w*|плат[её]ж\w*|долг\w*)\b.{0,80}\b(?:сегодня|до конца дня|просроч\w*)\b",
        )
        if any(re.search(pattern, body, re.IGNORECASE) for pattern in safety_patterns):
            return "deterministic_safety_signal"
        return None

    def _triage_actor_context(self, event: dict[str, object], user_id: str) -> dict[str, str] | None:
        """Resolve a direct peer only from this user's registered account IDs."""
        if (event.get("source") != "telegram" or event.get("conversation_kind") in {"group", "channel"}) and event.get("direction") == "incoming":
            conversation = self._store.conversation(str(event.get("conversation_id") or ""), user_id=user_id) or {}
            if not conversation:
                return None
            account_ref = str(event.get("account_ref") or "")
            accounts = self._store.accounts(user_id=user_id)
            matches = [account for account in accounts if account["id"] == account_ref
                       or (str(event.get("source") or "").split(":", 1)[0] in {"gmail", "email"}
                           and account.get("credential_ref") == "himalaya:" + account_ref)]
            if len(matches) != 1:
                return None
            sender = str(conversation.get("display_name") or event.get("sender") or "")
            if event.get("conversation_kind") in {"group", "channel"}:
                current = next((message for message in conversation.get("messages", [])
                                if message.get("message_id") == event.get("message_id")), {})
                sender = str(current.get("sender_name") or event.get("sender") or "")
                for attachment in self._store.attachments_for_message(
                    source=str(event.get("source") or ""), message_id=str(event.get("message_id") or ""), user_id=user_id,
                ):
                    if attachment.get("kind") != "telegram_routing":
                        continue
                    try:
                        author = json.loads(str(attachment.get("provider_ref") or "{}"))
                    except (TypeError, ValueError):
                        continue
                    if not isinstance(author, dict):
                        continue
                    name = str(author.get("author_name") or "")
                    if name and (author.get("author_resolved") is True or name != author.get("group_name")):
                        sender = name
                    elif author.get("author_username"):
                        sender = "@" + str(author["author_username"]).lstrip("@")
            return {
                "sender_display_name": sender[:320],
                "receiver_account_id": str(matches[0]["id"]),
                "receiver_display_name": str(matches[0]["display_name"])[:320],
                "conversation_kind": str(event.get("conversation_kind") or ""),
            }
        if (event.get("source") != "telegram" or event.get("direction") != "incoming"
                or event.get("conversation_kind") != "direct"):
            return None
        peer_id = str(event.get("peer_id") or "")
        receiver_id = str(event.get("account_ref") or "")
        if not re.fullmatch(r"[1-9][0-9]{0,19}", peer_id):
            return None
        sender_id = f"telegram:{peer_id}"
        if sender_id == receiver_id:
            return None
        accounts = {str(item["id"]): item for item in self._store.accounts(user_id=user_id)
                    if item.get("provider") == "telegram"}
        sender = accounts.get(sender_id)
        receiver = accounts.get(receiver_id)
        if receiver is None:
            return None
        return {
            "sender_account_id": sender_id,
            "sender_display_name": str(sender["display_name"] if sender else event.get("sender") or peer_id)[:320],
            "receiver_account_id": receiver_id,
            "receiver_display_name": str(receiver["display_name"])[:320],
        }

    def _cached_summary_and_refresh(
        self, *, conversation_id: str, current_message_id: str,
        current_message_source: str = "",
        generator: object, user_id: str, should_continue: Callable[[], bool] | None = None,
    ) -> str:
        """Refresh the cache and return the newest summary for this triage.

        Summarization is an optimization, never a prerequisite for receiving or
        triaging a message.  A missing/failed summarizer therefore leaves the
        durable cursor untouched so a later event can retry the same increment.
        """
        work = self._store.conversation_summary_work(
            conversation_id, through_message_id=current_message_id, user_id=user_id,
            through_message_source=current_message_source,
        )
        if work is None:
            return ""
        previous = str(work.get("previous_summary") or "")
        messages = work.get("new_messages")
        summarize = getattr(generator, "summarize_conversation", None)
        if not callable(summarize) or not isinstance(messages, list) or not messages:
            return previous
        model_messages = self._hydrate_ai_images(messages, user_id=user_id)
        try:
            if should_continue is not None and not should_continue():
                return previous
            updated = summarize(
                conversation_id=conversation_id,
                previous_summary=previous,
                new_messages=model_messages,
                token_budget=int(work["summary_token_budget"]),
            )
            if not isinstance(updated, str) or not updated.strip():
                raise ValueError("conversation summarizer returned an empty summary")
            last = max(messages, key=lambda m: int(m["message_rowid"]))
            saved = self._store.save_conversation_summary(
                conversation_id,
                summary=updated,
                expected_through_message_rowid=int(work["expected_through_message_rowid"]),
                through_message_rowid=int(last["message_rowid"]),
                through_message_id=str(last.get("message_id") or ""),
                summarized_message_count=(
                    int(work["summarized_message_count"]) + len(messages)
                ),
                expected_messages=messages,
                expected_history_highwater=int(work["history_highwater"]),
                user_id=user_id,
            )
            if saved:
                persisted = self._store.conversation_summary(
                    conversation_id, through_message_id=current_message_id,
                    through_message_source=current_message_source, user_id=user_id,
                )
                return str((persisted or {}).get("summary") or "")
            concurrent = self._store.conversation_summary(
                conversation_id, through_message_id=current_message_id,
                through_message_source=current_message_source,
                user_id=user_id,
            )
            if concurrent is not None:
                return str(concurrent.get("summary") or previous)
            return ""
        except Exception as error:
            _LOG.warning(
                "conversation summary refresh failed for %s: %s",
                conversation_id, error,
            )
        return previous

    @staticmethod
    def _bounded_batch(events: list[dict[str, object]], token_budget: int) -> dict[str, object]:
        from .store import _estimated_tokens, _prefix_for_tokens
        remaining = max(64, token_budget // 2)
        messages = []
        for event in events:
            text = str(event["body"])
            body = _prefix_for_tokens(text, min(4000, remaining))
            if not body and text:
                break
            remaining -= _estimated_tokens(body)
            messages.append({key: event[key] for key in ("seq", "source", "message_id", "sender", "received_at")} |
                {"body": body, "body_truncated": body != text})
            if remaining <= 0:
                break
        return {"messages": messages, "total_messages": len(events),
                "omitted_messages": len(events)-len(messages)}

    def triage_workspace_event(
        self, *, event_seq: int, request_id: str, max_drafts: int = 2,
        user_id: str | None = None, retry_failed: bool = False, automatic: bool = False,
    ) -> dict[str, object]:
        if type(max_drafts) is not int or not 0 <= max_drafts <= 2:
            raise ValueError("max_drafts must be between 0 and 2")
        resolved_user = self._store._user(user_id)
        batch_events = []
        if automatic:
            # Even a direct worker POST must wait. A leased batch ages from its
            # first arrival, not its latest message; preserve that sealed window.
            with self._store._lock:
                arrived = self._store._connection.execute("""SELECT MIN(e.queued_at) FROM workspace_events e
                    WHERE e.user_id=? AND (e.seq=? OR e.seq IN (SELECT event_seq FROM workspace_batches
                      WHERE user_id=? AND leader_seq=?))""", (resolved_user,event_seq,resolved_user,event_seq)).fetchone()[0]
            if arrived is not None and time.time() < float(arrived)+300:
                return {"event_seq": event_seq, "request_id": request_id,
                        "status": "pending", "retryable": True, "drafts": []}
            batch_events = self._store.automatic_batch_events(event_seq, user_id=resolved_user)
        current, should_run = self._store.begin_workspace_triage(
            event_seq=event_seq, request_id=request_id, user_id=resolved_user,
            retry_failed=retry_failed,
        )
        if not should_run:
            if current["status"] == "running":
                return {
                    "event_seq": event_seq, "request_id": request_id,
                    "status": "pending", "retryable": True, "drafts": [],
                }
            return current
        event = self._store.workspace_event(event_seq, user_id=resolved_user)
        def silent_if_unneeded() -> dict[str, object] | None:
            if not automatic:
                return None
            check = self._store.automatic_event_check(event_seq, user_id=resolved_user)
            if check["needed"]:
                return None
            return self._store.complete_workspace_triage(
                event_seq=event_seq, request_id=request_id, user_id=resolved_user, draft_bodies=[],
                result={"decision": "silent", "importance": 0.0, "urgency": "none", "confidence": 1.0,
                    "reason_codes": [check["reason"]], "reason_ru": "Автоматический разбор больше не нужен.",
                    "action_required": False, "action_summary": "", "deadline_at": None,
                    "suggested_replies": [], "safety_override": False,
                    "policy_version": self._store.workspace_triage_settings(user_id=resolved_user)["policy_version"]})

        skipped = silent_if_unneeded()
        if skipped is not None:
            return skipped
        # Freeze the version before context preparation. Any reply/edit arriving
        # while history or images are read must make the eventual draft stale.
        try:
            draft_context, current_source = self._store.reply_generation_context(
                str(event["conversation_id"]), source=str(event["source"]),
                message_id=str(event["message_id"]), user_id=resolved_user,
            )
        except KeyError:
            return self._store.fail_workspace_triage(event_seq=event_seq, request_id=request_id,
                error="Исходное сообщение удалено или недоступно", user_id=resolved_user)
        event = {**event, "body": str(current_source["body"]),
                 "sender": str(current_source["sender"]), "direction": str(current_source["direction"]),
                 "received_at": float(current_source["received_at"])}
        owner_followups = self._store.owner_messages_after(
            str(event["conversation_id"]), str(event["message_id"]), user_id=resolved_user,
        )
        chat = self._store.evaluate_workspace_event(
            conversation_id=str(event["conversation_id"]), source=str(event["source"]),
            message_id=str(event["message_id"]), user_id=resolved_user,
        )
        settings = self._store.workspace_triage_settings(user_id=resolved_user)
        override = self._deterministic_triage_override(event, chat)
        if not chat["allowed"]:
            result = {
                "decision": "silent", "importance": 0.0, "urgency": "none", "confidence": 1.0,
                "reason_codes": ["workspace_policy_denied"],
                "reason_ru": "Чат отключён текущей политикой обработки.",
                "action_required": False, "action_summary": "", "deadline_at": None,
                "suggested_replies": [], "safety_override": False,
                "policy_version": settings["policy_version"],
            }
            return self._store.complete_workspace_triage(
                event_seq=event_seq, request_id=request_id, result=result,
                draft_bodies=[], user_id=resolved_user,
            )
        if automatic:
            batch_events = self._store.automatic_batch_events(event_seq, user_id=resolved_user)
        generator = self._generator_for(resolved_user)
        if not callable(getattr(generator, "triage_with_context", None)):
            # Per-user BYOK currently owns opt-in draft generation only. Inbox
            # triage and cache summaries stay on the deployment-owned adaptive
            # agent so every user gets the same bounded tool loop.
            generator = self._generator
        context_settings = self._store.context_settings(user_id=resolved_user)
        skipped = silent_if_unneeded()
        if skipped is not None:
            return skipped
        cached_summary = self._cached_summary_and_refresh(
            conversation_id=str(event["conversation_id"]), generator=generator,
            current_message_id=str(event["message_id"]), user_id=resolved_user,
            current_message_source=str(event["source"]),
            should_continue=(lambda: bool(self._store.automatic_event_check(event_seq, user_id=resolved_user)["needed"])) if automatic else None,
        )
        history = self._store.bounded_conversation_context(
            str(event["conversation_id"]),
            current_message_id=str(event["message_id"]),
            current_message_source=str(event["source"]),
            user_id=resolved_user,
        )
        triage_image_budget = [_AI_IMAGE_MAX_COUNT]
        # The current message owns the first slots in the bounded hydration
        # budget. Older images may add context, but must never crowd out the
        # pixels that caused this triage operation.
        latest_attachments = self._hydrate_ai_images([{
            "source": str(event["source"]),
            "message_id": str(event["message_id"]),
            "attachments": self._store.attachments_for_message(
                source=str(event["source"]), message_id=str(event["message_id"]),
                user_id=resolved_user,
            ),
        }], user_id=resolved_user, image_budget=triage_image_budget)[0].get("attachments")
        history = self._hydrate_ai_images(
            history, user_id=resolved_user, image_budget=triage_image_budget,
        )
        message = InboxMessage(
            source=str(event["source"]), message_id=str(event["message_id"]),
            sender=str(event["sender"]), body=str(event["body"]),
            received_at=float(event["received_at"]), direction=str(event["direction"]),
            conversation_kind=str(event["conversation_kind"]), peer_id=str(event["peer_id"]),
            sender_is_bot=bool(event["sender_is_bot"]),
            attachments=tuple(latest_attachments if isinstance(latest_attachments, list) else ()),
        )
        anchor_conversation_id = str(event["conversation_id"])
        anchor_message_id = str(event["message_id"])

        def _older_context(before_message_id: str) -> list[dict[str, object]]:
            anchor = before_message_id.strip() or anchor_message_id
            if not anchor:
                return []
            page = self._store.bounded_conversation_context(
                anchor_conversation_id, before_message_id=anchor, user_id=resolved_user,
                current_message_source=str(event["source"]) if anchor == anchor_message_id else "",
                message_limit=int(context_settings["max_message_count"]),
                token_limit=int(context_settings["max_token_budget"]),
            )
            return self._hydrate_ai_images(
                page, user_id=resolved_user, image_budget=triage_image_budget,
            )

        triage = getattr(generator, "triage_with_context", None)
        try:
            if not callable(triage):
                raise RuntimeError("configured AI generator does not support importance triage")
            skipped = silent_if_unneeded()
            if skipped is not None:
                return skipped
            batch_events = self._store.automatic_batch_events(event_seq, user_id=resolved_user) if automatic else []
            generated = triage(
                conversation_id=anchor_conversation_id, latest_message=message,
                history=history, max_drafts=max_drafts,
                actor_context={**(self._triage_actor_context(event, resolved_user) or {}),
                    **({"owner_messages_after_current": owner_followups} if owner_followups else {}),
                    **({"incoming_batch": self._bounded_batch(batch_events, int(context_settings["max_token_budget"]))} if batch_events else {})} or None,
                history_reader=_older_context,
                cached_summary=cached_summary,
                initial_context_messages=int(context_settings["message_count"]),
                max_context_messages=int(context_settings["max_message_count"]),
                max_context_token_budget=int(context_settings["max_token_budget"]),
            )
            if not isinstance(generated, dict):
                raise ValueError("AI triage result must be an object")
            importance = float(generated["importance"])
            confidence = float(generated["confidence"])
            if not 0 <= importance <= 1 or not 0 <= confidence <= 1:
                raise ValueError("AI triage scores must be between 0 and 1")
            if not settings["enabled"]:
                decision = "notify"
            elif override:
                decision = "notify"
            elif confidence < float(settings["min_confidence"]):
                decision = "review"
            elif importance >= float(settings["threshold"]):
                decision = "notify"
            else:
                decision = "silent"
            replies = generated.get("suggested_replies")
            if not isinstance(replies, list):
                raise ValueError("AI triage suggested_replies must be an array")
            draft_bodies = [
                str(item.get("body") or "").strip()
                for item in replies[:max_drafts] if isinstance(item, dict)
                and str(item.get("body") or "").strip()
            ]
            if any(len(body) > 2000 for body in draft_bodies):
                raise ValueError("AI triage draft exceeds limit")
            if decision == "silent":
                draft_bodies = []
            codes = generated.get("reason_codes")
            if not isinstance(codes, list) or any(not isinstance(code, str) for code in codes):
                raise ValueError("AI triage reason_codes must be strings")
            result = {
                "decision": decision, "importance": importance,
                "urgency": str(generated.get("urgency") or "none"), "confidence": confidence,
                "reason_codes": (
                    (["triage_disabled"] if not settings["enabled"] else [])
                    + ([override] if override else []) + [str(code)[:64] for code in codes[:8]]
                )[:8],
                "reason_ru": str(generated.get("reason_ru") or "")[:500],
                "action_required": bool(generated.get("action_required")),
                "action_summary": str(generated.get("action_summary") or "")[:500],
                "deadline_at": generated.get("deadline_at"),
                "suggested_replies": [{"body": body} for body in draft_bodies],
                "safety_override": bool(override),
                "policy_version": settings["policy_version"],
            }
        except Exception as error:
            skipped = silent_if_unneeded()
            if skipped is not None:
                return skipped
            if override:
                result = {
                    "decision": "notify", "importance": 1.0, "urgency": "high", "confidence": 1.0,
                    "reason_codes": [override],
                    "reason_ru": "Сработало локальное правило безопасности или важного контакта.",
                    "action_required": True, "action_summary": "Проверить сообщение вручную.",
                    "deadline_at": None, "suggested_replies": [], "safety_override": True,
                    "policy_version": settings["policy_version"],
                }
                return self._store.complete_workspace_triage(
                    event_seq=event_seq, request_id=request_id, result=result,
                    draft_bodies=[], user_id=resolved_user,
                )
            return self._store.fail_workspace_triage(
                event_seq=event_seq, request_id=request_id,
                error=(
                    f"{type(error).__name__}: "
                    f"{str(error).strip()[:280] or 'triage generation failed'}"
                ), user_id=resolved_user,
            )
        skipped = silent_if_unneeded()
        if skipped is not None:
            return skipped
        return self._store.complete_workspace_triage(
            event_seq=event_seq, request_id=request_id, result=result,
            draft_bodies=draft_bodies, user_id=resolved_user, context_snapshot=draft_context,
        )

    def send_workspace_triage(
        self, *, event_seq: int, request_id: str, draft_id: str, actor: str,
        confirm: bool, user_id: str | None = None,
    ) -> dict[str, object]:
        if confirm is not True:
            raise ValueError("exact_confirmation_required")
        resolved_user = self._store._user(user_id)
        event = self._store.workspace_event(event_seq, user_id=resolved_user)
        triage = self._store.workspace_triage(
            event_seq=event_seq, request_id=request_id, user_id=resolved_user,
        )
        selected = str(triage.get("selected_draft_id") or "")
        if selected and selected != draft_id:
            raise ValueError("triage_choice_conflict")
        if triage.get("send_state") == "sent":
            return {
                "event_seq": event_seq, "request_id": request_id, "sent": True,
                "draft_id": draft_id, "receipt": triage.get("receipt"), "idempotent": True,
            }
        if triage.get("send_state") == "sending":
            raise ValueError("delivery_outcome_uncertain")
        policy = self._store.evaluate_workspace_event(
            conversation_id=str(event["conversation_id"]), source=str(event["source"]),
            message_id=str(event["message_id"]), user_id=resolved_user,
        )
        if not policy["allowed"]:
            raise PermissionError("workspace policy no longer allows this chat")
        drafts = {str(item["id"]): item for item in triage.get("drafts", [])}
        if draft_id not in drafts:
            raise ValueError("triage_draft_mismatch")
        snapshot = {
            "expected_text": str(drafts[draft_id]["body"]),
            "expected_chat_id": str(event["conversation_id"]),
            "expected_attachments": [],
        }
        draft = self._store.claim_draft_send(
            draft_id, user_id=resolved_user, expected_snapshot=snapshot,
        )
        attempt_generation = int(self._store.draft_delivery_state(
            draft_id, user_id=resolved_user)["generation"])
        try:
            send = self._prepare_claimed_draft(draft, user_id=resolved_user)
        except Exception:
            self._store.release_reconciled_delivery(draft_id, user_id=resolved_user,
                expected_generation=attempt_generation, reason="preparation_failed_before_provider_io")
            raise
        try:
            self._store.claim_workspace_triage_send(
                event_seq=event_seq, request_id=request_id, draft_id=draft_id,
                actor=actor, user_id=resolved_user,
            )
        except Exception:
            self._store.release_reconciled_delivery(draft_id, user_id=resolved_user,
                expected_generation=attempt_generation, reason="triage_claim_failed_before_provider_io")
            raise
        try:
            receipt = send()
        except DeliveryNotSubmittedError:
            # Refused before provider IO: the triage claim and the draft claim
            # are both released, so an exact retry is possible and nothing is
            # left stuck in an ambiguous sending state.
            self._store.release_reconciled_delivery(draft_id, user_id=resolved_user,
                expected_generation=attempt_generation, reason="provider_preflight_proved_not_submitted")
            self._store.release_workspace_triage_send(
                event_seq=event_seq, request_id=request_id, draft_id=draft_id,
                user_id=resolved_user)
            raise
        approved = self._commit_accepted_draft(
            draft_id, receipt, user_id=resolved_user,
            expected_attempt_generation=attempt_generation)
        self._store.complete_workspace_triage_send(
            event_seq=event_seq, request_id=request_id, draft_id=draft_id,
            receipt=receipt, user_id=resolved_user,
        )
        return {
            "event_seq": event_seq, "request_id": request_id, "sent": True,
            "draft_id": approved.id, "receipt": approved.receipt, "idempotent": False,
        }

    def read_conversation(self, *, conversation_id: str, message_id: str, automatic: bool = True, user_id: str | None = None) -> dict[str, object]:
        user = self._store._user(user_id)
        if not self._store.capability_enabled('read', user_id=user):
            raise PermissionError('read_capability_disabled')
        conversation = self._store.conversation(conversation_id, user_id=user)
        if conversation is None: raise ValueError('conversation not found')
        cursor = self._store.read_cursor(conversation_id, message_id, user_id=user)
        if cursor is None or cursor['direction'] == 'outgoing': raise ValueError('exact incoming read cursor required')
        if automatic and self._store.user_preference('auto_read',user_id=user,default='true') != 'true':
            return {'changed':0,'skipped':'stealth','provider_acknowledged':False}
        acknowledged = False
        if conversation['source'] == 'telegram':
            account = str(conversation.get('account_ref') or '')
            peer = str(conversation.get('peer_id') or '')
            accounts = self._store.accounts(user_id=user)
            if not any(a['id']==account and a['enabled'] and 'read' in a['capabilities'] for a in accounts):
                raise ValueError('read account is unavailable')
            acknowledge = getattr(self.telegram_outbox,'acknowledge',None)
            if not account or not peer or not callable(acknowledge): raise ValueError('account-bound read receipt unavailable')
            raw_id = message_id.removeprefix(account+'|')
            if ':' in raw_id:
                id_peer,provider_id=raw_id.rsplit(':',1)
                if id_peer!=peer: raise ValueError('read cursor peer mismatch')
            else: provider_id=raw_id
            if not provider_id.isdigit() or int(provider_id)<=0: raise ValueError('invalid Telegram read cursor')
            acknowledge(account_ref=account,chat_id=peer,message_id=provider_id)
            self._store.telegram_mirror_state(account_ref=account,peer_id=peer,user_id=user,read_inbox_max_id=int(provider_id))
            acknowledged = True
        changed = self._store.mark_read_through(conversation_id,message_id,user_id=user)
        return {'changed':changed,'provider_acknowledged':acknowledged}

    def react_to_message(
        self, *, conversation_id: str, message_id: str, emoji: str,
        confirm: bool | None = None, user_id: str | None = None, request_id: str = '', principal=None,
    ) -> dict[str, object]:
        if confirm is False:
            return {"ok": False, "error": "exact_confirmation_required"}
        if not isinstance(emoji, str) or len(emoji) > 16 or emoji and not emoji.strip():
            return {"ok": False, "error": "invalid_emoji"}
        emoji = emoji.strip()
        message_id = str(message_id or "").strip()
        if not message_id:
            return {"ok": False, "error": "message_id_required"}
        resolved_user = self._store._user(user_id)
        conversation = self._store.conversation(conversation_id, user_id=resolved_user)
        if conversation is None:
            return {"ok": False, "error": "conversation_not_found"}
        source = str(conversation.get("source") or "")
        if source not in {"telegram", "max", "vk"}:
            return {"ok": False, "error": "reaction_not_supported_for_source"}
        from .messenger import Messenger
        principal = principal or self._store.owner()
        if principal.user_id != resolved_user:
            return {"ok": False, "error": "principal_user_mismatch"}
        messenger = Messenger(self._store, self, principal)
        account_ref = str(conversation.get('account_ref') or '')
        request_id = request_id or ('web-react-' + uuid.uuid4().hex)
        accepted = messenger.safe_action(account_ref, conversation_id, message_id,
            'react', {'emoji':emoji}, request_id)
        return {"ok": True, "reacted": accepted['status'] == 'accepted',
            "source": source, "action": accepted, "receipt": accepted.get('receipt')}

    def deep_workspace_triage(
        self, *, event_seq: int, request_id: str, actor: str,
        user_id: str | None = None,
    ) -> dict[str, object]:
        resolved_user = self._store._user(user_id)
        event = self._store.workspace_event(event_seq, user_id=resolved_user)
        policy = self._store.evaluate_workspace_event(
            conversation_id=str(event["conversation_id"]), source=str(event["source"]),
            message_id=str(event["message_id"]), user_id=resolved_user,
        )
        if not policy["allowed"]:
            raise PermissionError("workspace policy no longer allows this chat")
        triage = self._store.mark_workspace_triage_deep(
            event_seq=event_seq, request_id=request_id, actor=actor, user_id=resolved_user,
        )
        message = {
            "source": event["source"], "message_id": event["message_id"],
            "sender": event["sender"], "body": event["body"],
            "received_at": event["received_at"],
        }
        return {
            "ok": True,
            "event": {key: event[key] for key in (
                "seq", "source", "message_id", "conversation_id", "account_ref", "peer_id",
            )},
            "message": message,
            "input": {
                "request_id": request_id, "actor": actor,
                "owner_messages_after_current": self._store.owner_messages_after(
                    str(event["conversation_id"]), str(event["message_id"]), user_id=resolved_user,
                ),
                "triage": triage.get("triage"),
                "cached_summary": str((self._store.conversation_summary(
                    str(event["conversation_id"]),
                    through_message_id=str(event["message_id"]), user_id=resolved_user,
                    through_message_source=str(event["source"]),
                ) or {}).get("summary") or ""),
                "recent_context": self._store.bounded_conversation_context(
                    str(event["conversation_id"]),
                    current_message_id=str(event["message_id"]),
                    current_message_source=str(event["source"]),
                    user_id=resolved_user,
                ),
            },
        }

    def triage_conversation_secretary(
        self, *, conversation_id: str, actor: str,
        user_id: str | None = None,
    ) -> dict[str, object]:
        """Run or reuse the canonical triage for UserIO's selected chat."""
        resolved_user = self._store._user(user_id)
        overview = self._store.conversation_secretary(
            conversation_id, user_id=resolved_user,
        )
        event_seq = overview["conversation"].get("event_seq")
        if type(event_seq) is not int:
            raise ValueError("conversation has no incoming message to analyse")
        current = overview.get("triage")
        request_id = (
            str(current.get("request_id") or "")
            if isinstance(current, dict) and current.get("event_seq") == event_seq
            else f"userio-web-triage-{event_seq}"
        )
        if not request_id:
            request_id = f"userio-web-triage-{event_seq}"
        # An explicit owner request may repair an empty cache after its earlier
        # summary failed, without repeating an already completed classification.
        if (isinstance(current, dict) and current.get("status") == "completed"
                and not overview.get("summary")):
            generator = self._generator_for(resolved_user)
            if not callable(getattr(generator, "triage_with_context", None)):
                generator = self._generator
            self._cached_summary_and_refresh(
                conversation_id=conversation_id,
                current_message_id=str(overview["conversation"]["message_id"]),
                current_message_source=str(overview["conversation"].get("message_source") or ""),
                generator=generator, user_id=resolved_user,
            )
        result = self.triage_workspace_event(
            event_seq=event_seq, request_id=request_id, max_drafts=2,
            user_id=resolved_user, retry_failed=True,
        )
        # Preserve the exact initial event snapshot if a newer message arrives,
        # while returning the summary that this operation actually persisted.
        summary = self._store.conversation_summary(
            conversation_id,
            through_message_id=str(overview["conversation"]["message_id"]),
            through_message_source=str(overview["conversation"].get("message_source") or ""),
            user_id=resolved_user,
        )
        return {
            **overview,
            "summary": str((summary or {}).get("summary") or ""),
            "triage": result,
            "actor": str(actor or "")[:128],
        }

    def request_conversation_secretary_deep(
        self, *, conversation_id: str, actor: str, retry_of_job_id: str = "",
        user_id: str | None = None,
    ) -> dict[str, object]:
        """Persist one idempotent deep-analysis request for the exact selected chat."""
        resolved_user = self._store._user(user_id)
        if retry_of_job_id:
            parent = self._store.conversation_secretary_job(retry_of_job_id, user_id=resolved_user)
            if parent["conversation_id"] != conversation_id:
                raise ValueError("secretary retry conversation mismatch")
            if parent["status"] != "failed":
                raise ValueError("only a failed secretary job can be retried")
            self.deep_workspace_triage(
                event_seq=int(parent["event_seq"]), request_id=str(parent["triage_request_id"]),
                actor=actor, user_id=resolved_user,
            )
            job = self._store.retry_conversation_secretary_job(
                job_id=retry_of_job_id, actor=actor,
                conversation_id=conversation_id, user_id=resolved_user,
            )
            return {
                **self._store.conversation_secretary(conversation_id, user_id=resolved_user),
                "deep": job,
            }
        overview = self.triage_conversation_secretary(
            conversation_id=conversation_id, actor=actor, user_id=resolved_user,
        )
        triage = overview.get("triage")
        if not isinstance(triage, dict) or str(triage.get("status") or "") not in {
            "completed", "review",
        }:
            raise RuntimeError("secretary triage is not ready for deep analysis")
        event_seq = int(triage["event_seq"])
        request_id = str(triage["request_id"])
        self.deep_workspace_triage(
            event_seq=event_seq, request_id=request_id, actor=actor,
            user_id=resolved_user,
        )
        job = self._store.create_conversation_secretary_job(
            conversation_id=conversation_id, event_seq=event_seq,
            triage_request_id=request_id, actor=actor,
            identity=overview["conversation"], user_id=resolved_user,
        )
        return {
            **overview,
            "triage": triage,
            "deep": job,
        }

    def feedback_workspace_triage(
        self, *, event_seq: int, request_id: str, label: str, actor: str,
        user_id: str | None = None,
    ) -> dict[str, object]:
        resolved_user = self._store._user(user_id)
        recorded = self._store.record_workspace_triage_feedback(
            event_seq=event_seq, request_id=request_id, label=label, actor=actor,
            user_id=resolved_user,
        )
        if label == "ignore_chat":
            event = self._store.workspace_event(event_seq, user_id=resolved_user)
            self._store.set_workspace_chat_rule(
                conversation_id=str(event["conversation_id"]), action="ignore",
                reason="importance triage feedback", user_id=resolved_user,
            )
        return {"ok": True, "event_seq": event_seq, "request_id": request_id,
                "feedback": recorded["feedback"]}

    def _notify_drafts_if_still_proposed(
        self, draft_ids: Sequence[str], *, user_id: str | None = None,
    ) -> None:
        notifier = self.draft_notifier
        if notifier is None:
            return
        resolved_user_id = self._store._user(user_id)
        proposed: list[ReplyDraft] = []
        for draft_id in draft_ids:
            try:
                draft = self._store.draft(str(draft_id), user_id=resolved_user_id)
            except KeyError:
                continue
            if draft.status == "proposed" and not self._store.draft_browser_notified(
                draft.id, user_id=resolved_user_id
            ):
                proposed.append(draft)
        if not proposed:
            return
        conversation = self._store.conversation(proposed[0].conversation_id, user_id=resolved_user_id)
        if conversation is None:
            return
        notify = getattr(notifier, "notify", None)
        if not callable(notify):
            return
        try:
            notify(user_id=resolved_user_id, conversation=conversation, drafts=proposed)
        except Exception as error:  # Notification failure must never lose the draft itself.
            _LOG.warning("draft approval notification failed for %s: %s", proposed[0].id, error)

    def _notify_drafts_for_approval(
        self, drafts: Sequence[ReplyDraft], *, user_id: str | None = None,
    ) -> None:
        draft_ids = [draft.id for draft in drafts if draft.status == "proposed"]
        if self.draft_notifier is None or not draft_ids:
            return
        if self.draft_notification_delay_seconds <= 0:
            self._notify_drafts_if_still_proposed(draft_ids, user_id=user_id)
            return
        timer = threading.Timer(
            self.draft_notification_delay_seconds,
            self._notify_drafts_if_still_proposed,
            args=(draft_ids,), kwargs={"user_id": user_id},
        )
        timer.daemon = True
        timer.start()

    def manual_approval_required(self, conversation: dict) -> bool:
        """True when the manual-approve lock forces explicit approve-to-send for this conversation.

        The lock is the deployment's opt-in (USERIO_SMS_MANUAL_APPROVE_ONLY): even a
        conversation whose response_mode is auto_send stays a proposed draft until a
        human explicitly approves it.
        """
        scoped = getattr(self.telegram_outbox, "source_bound_pair", None)
        if conversation.get("source") == "telegram" and callable(scoped) and scoped(
                str(conversation.get("account_ref") or ""), str(conversation.get("peer_id") or "")):
            return True
        if self.sms_manual_approve and str(conversation.get("source") or "") == "sms":
            return True
        return self.max_manual_approve and str(conversation.get("source") or "") == "max"

    def receive_and_plan(
        self, message: InboxMessage, *, route_id: str, user_id: str | None = None
    ) -> tuple[str, bool, ReplyDraft | None]:
        user_id = self._store.default_user_id if user_id is None else user_id
        conversation_id, accepted = self.receive(message, route_id=route_id, user_id=user_id)
        if not accepted:
            return conversation_id, False, None
        # A matched opt-in rule already has a durable exclusive claim.
        # Do not also generate/auto-send an AI draft for that event.
        if self.auto_reply_rules.claimed_for(user_id, conversation_id, message.message_id):
            return conversation_id, True, None
        draft = self.propose(conversation_id, message, user_id=user_id)
        conversation = self._store.conversation(conversation_id, user_id=user_id)
        if (
            conversation and conversation["response_mode"] == "auto_send"
            and not self.manual_approval_required(conversation)
        ):
            draft = self.approve(draft.id, user_id=user_id)
        else:
            self._notify_drafts_for_approval([draft], user_id=user_id)
        return conversation_id, True, draft

    def propose(
        self, conversation_id: str, message: InboxMessage, *, user_id: str | None = None
    ) -> ReplyDraft:
        return self.propose_variants(conversation_id, message, limit=1, user_id=user_id)[0]

    def propose_from_conversation(
        self, conversation_id: str, *, limit: int = 3, user_id: str | None = None
    ) -> list[ReplyDraft]:
        """Run the opt-in AI action against the latest stored inbound message."""
        conversation = self._store.conversation(conversation_id, user_id=user_id)
        if conversation is None:
            raise KeyError("conversation not found")
        latest = self._store.latest_incoming_message(conversation_id, user_id=user_id)
        if latest is None:
            raise ValueError("conversation has no incoming message to reply to")
        message = InboxMessage(
            source=str(latest["source"]), message_id=str(latest["message_id"]), sender=str(latest["sender"]),
            body=str(latest["body"]), received_at=float(latest["received_at"]),
            direction=str(latest["direction"]), attachments=tuple(latest.get("attachments") or ()),
        )
        return self.propose_for_approval(
            conversation_id, message, limit=limit, user_id=user_id
        )

    def propose_for_approval(
        self, conversation_id: str, message: InboxMessage, *, limit: int = 3,
        user_id: str | None = None,
    ) -> list[ReplyDraft]:
        drafts = self.propose_variants(
            conversation_id, message, limit=limit, user_id=user_id
        )
        self._notify_drafts_for_approval(drafts, user_id=user_id)
        return drafts



    def threaded_reply_supported(self, conversation: dict) -> bool:
        """Whether this route can deliver a real provider-threaded reply.

        Only a route that can carry the approved source anchor qualifies. The
        relay route threads the approved source message itself; the connector
        route carries the anchor explicitly. Every other route would drop it,
        so an anchor is refused there instead of being accepted and ignored.
        """
        if str(conversation.get("source") or "") != "telegram":
            return False
        outbox = self.telegram_outbox
        if outbox is None:
            return False
        scoped = getattr(outbox, "source_bound_pair", None)
        if callable(scoped):
            # A relay bridge threads its own exact pair and hands every other
            # pair to a path that cannot carry the anchor.
            return bool(scoped(str(conversation.get("account_ref") or ""),
                               str(conversation.get("peer_id") or "")))
        return _outbox_reply_capable(outbox)

    def _reply_anchor(self, conversation: dict, *, user_id: str,
                      reply_to: Mapping[str, object]) -> str:
        """Resolve the approved reply anchor to its stored source message.

        The anchor is immutable and bound to this account and chat: the stored
        source message must be an incoming message of this very conversation,
        and the reviewed source text must match it exactly.
        """
        if not isinstance(reply_to, Mapping) or set(reply_to) - {'message_id', 'expected_text', 'thread_id'}:
            raise ContactStartError('reply_to_must_be_a_source_bound_object')
        message_id = str(reply_to.get('message_id') or '').strip()
        expected_text = reply_to.get('expected_text')
        thread_id = str(reply_to.get('thread_id') or '').strip()
        if not message_id or not isinstance(expected_text, str) or not expected_text:
            raise ContactStartError('reply_to_requires_message_id_and_source_text')
        if not re.fullmatch(r'[1-9][0-9]*', message_id):
            raise ContactStartError('reply_to_message_id_must_be_a_provider_id')
        account = str(conversation.get('account_ref') or '')
        peer = str(conversation.get('peer_id') or '')
        if not account or not peer:
            raise ContactStartError('reply_to_requires_a_bound_conversation')
        stored_id = f"{account}|{peer}:{message_id}"
        source = self._store.message(stored_id, source=str(conversation.get('source') or ''),
                                     user_id=user_id)
        if source is None:
            raise ContactStartError('reply_to_message_not_found')
        if str(source.get('conversation_id') or '') != str(conversation.get('id') or ''):
            raise ContactStartError('reply_to_not_in_conversation')
        if str(source.get('direction') or '') != 'incoming':
            raise ContactStartError('reply_to_must_be_incoming')
        if str(source.get('body') or '') != expected_text:
            raise ContactStartError('reply_to_source_text_mismatch')
        source_thread = str(source.get('provider_thread_id') or '')
        if thread_id and source_thread and thread_id != source_thread:
            raise ContactStartError('reply_to_thread_mismatch')
        return stored_id

    def prepare_manual_message(self, conversation_id: str, *, body: str,
                               media=None,
                            request_id: str, user_id: str | None = None, upload_id: str = '',
                               notify: bool = True,
                               reply_to: Mapping[str, object] | None = None) -> ReplyDraft:
        """Prepare one durable draft; delivery always uses approve and its receipt."""
        conversation_id = self._store.resolve_conversation_id(conversation_id, user_id=user_id)
        if not re.fullmatch(r"[a-zA-Z0-9_-]{16,80}", request_id):
            raise ValueError("request_id is required")
        text = body.strip()
        if not text and not upload_id and not media:
            raise ValueError("Сообщение не может быть пустым")
        user = self._store._user(user_id)
        conv=self._store.conversation(conversation_id,user_id=user)
        if conv is None:
            raise KeyError('conversation not found')
        anchor = ''
        if reply_to:
            # There is no default reply target. An anchor is accepted only
            # where the approved send can really thread it.
            if not self.threaded_reply_supported(conv):
                raise ContactStartError('reply_to_unsupported_for_route')
            anchor = self._reply_anchor(conv, user_id=user, reply_to=reply_to)
        if upload_id and (not conv or conv['source'] not in {'vk','max'}):
            raise ValueError('Вложения поддерживаются в личных VK и MAX')
        draft_id = "draft_web_" + hashlib.sha256(f"{user}:{request_id}".encode()).hexdigest()
        media_ids = []
        if media is not None:
            if conv['source']!='telegram' or reply_to or not isinstance(media,list) or not 1<=len(media)<=10:
                raise ValueError('telegram_media_required')
            from .messenger_uploads import MessengerUploads
            uploads = MessengerUploads(self._store,user)
            binding = {k:conv[k] for k in ('id','account_ref','peer_id')}
            for index,item in enumerate(media):
                if not isinstance(item,dict) or set(item)!={'filename','mime_type','data_base64','sha256'}:
                    raise ValueError('invalid_media')
                media_ids.append(uploads.stage(binding,request_id=f'{draft_id}:{index}',max_bytes=16*1024**2,**item)['upload_id'])
        created = False
        with self._manual_send_lock:
            try:
                draft = self._store.draft(draft_id, user_id=user)
            except KeyError:
                draft = ReplyDraft(draft_id, conversation_id, text, "proposed")
                if media_ids:
                    self._store.add_draft(draft,user_id=user,media_ids=media_ids)
                else:
                    self._persist_reply_draft(draft, user_id=user, reply_anchor=anchor)
                created = True
            if conv['source']=='telegram' and [m['upload_id'] for _,m,_ in self._store.draft_attachment_snapshot(draft_id,user_id=user)] != media_ids:
                raise ValueError('draft_media_conflict')
            if draft.body != text or draft.conversation_id != conversation_id:
                raise ValueError("Этот запрос уже относится к другому сообщению")
            if anchor:
                # The same request id must never change its approved source.
                stored = self._store.draft_reply_anchor(draft.id, user_id=user)
                if str(stored.get('message_key') or '') != anchor:
                    raise ContactStartError('request_id_reused_with_different_reply_to')
            if draft.status == "sending":
                raise DeliveryUnavailableError("Результат отправки уточняется. Не отправляйте это сообщение повторно.")
            if conv and conv['source']=='vk':
                from .vk_web import VKWeb
                VKWeb(self,user).bind(draft,conv,upload_id)
            if conv and conv['source']=='max' and upload_id:
                from .max_web import MaxWeb
                MaxWeb(self,user).bind(draft,conv,upload_id)
        if created and notify:
            self._notify_drafts_for_approval([draft], user_id=user)
        return draft

    @staticmethod
    def _first_contact_subject(body: str) -> str:
        """Subject of a mail that opens a new conversation."""
        text = str(body or "").strip()
        first = text.splitlines()[0].strip() if text else ""
        return first[:120] or "Сообщение из UserIO"

    def _relay_history_binding(self, user_id, account_ref):
        from .messenger_relay import RelayMessengerProvider
        from .relay_history_connector import RelayHistoryConnector
        from .messenger_telegram_mirror import TelegramMirrorProvider
        from .mirror_history_connector import MirrorHistoryConnector
        provider = self.messenger_providers.get(account_ref)
        if isinstance(provider, RelayMessengerProvider) and provider.authorized_user == user_id:
            return RelayHistoryConnector(self._store, provider, user_id, account_ref)
        if provider is None:
            record=next((a for a in self._store.accounts(user_id=user_id) if a['id']==account_ref),None)
            if record and str(record.get('credential_ref') or '').startswith('telegram-qr:'):
                provider=TelegramMirrorProvider(self,account_ref,user_id)
        if isinstance(provider, TelegramMirrorProvider) and provider.authorized_user == user_id:
            return MirrorHistoryConnector(self._store,provider,user_id,account_ref)
        return None

    def max_client_for(self,conversation,user_id):
        from .max_accounts import owned_client
        return owned_client(self,user_id,str(conversation.get('account_ref') or 'max'))

    def require_max_reply_account(self, conversation, user_id):
        account_ref = str(conversation.get('account_ref') or 'max')
        if not any(a['id']==account_ref and a['enabled'] and 'reply' in a['capabilities']
                   for a in self._store.accounts(user_id=user_id)):
            raise DeliveryUnavailableError('Отправка MAX выключена для этого аккаунта')

    def edit_message(self, conversation_id: str, *, message_id: str, body: str,
                     expected_body: str, user_id: str | None = None) -> dict:
        user = self._store._user(user_id)
        conv = self._store.conversation(conversation_id, user_id=user)
        if conv and conv['source']=='telegram':
            if not self._store.send_enabled(user_id=user) or not self._store.route_allowed(
                    user_id=user, source='telegram', route_id=str(conv['route_id'])):
                raise DeliveryUnavailableError('Изменение сообщений запрещено настройками аккаунта')
            account_ref=str(conv.get('account_ref') or '')
            record=self._store.message(message_id,source='telegram',user_id=user)
            prefix=account_ref+'|'+str(conv.get('peer_id') or '')+':'
            if (not record or record['conversation_id']!=conversation_id or record['direction']!='outgoing'
                    or not account_ref.startswith('telegram:') or not message_id.startswith(prefix)):
                raise ValueError('Можно изменять только своё сообщение в этом диалоге')
            if record['body']!=expected_body:
                raise ValueError('Сообщение уже изменилось. Обновите диалог.')
            if not isinstance(body,str) or not body.strip() or body==expected_body:
                raise ValueError('Введите новый текст сообщения')
            if len(body.encode('utf-16-le'))//2>4096:
                raise ValueError('Telegram ограничивает текст сообщения 4096 символами')
            # The same immutable source-bound approval journal used by the MCP
            # keeps Telegram edits single-submit and recoverable on uncertain I/O.
            from .messenger import Messenger
            from .contracts import UserPrincipal
            api=Messenger(self._store,self,UserPrincipal(user,'web-message-edit','user'))
            proposal=api.propose(account_ref,conversation_id,message_id,'edit',
                {'text':body,'expected_text':expected_body},'web-edit-'+uuid.uuid4().hex)
            accepted=api.approve(proposal['id'],proposal['hash'],True)
            if accepted.get('status')!='accepted':
                raise RuntimeError('Telegram edit was not confirmed')
            edited=self._store.message(message_id,source='telegram',user_id=user)
            if not edited or edited['body']!=body:
                raise RuntimeError('Telegram edit was accepted but the local readback is stale')
            return edited
        if conv and conv['source']=='vk':
            from .vk_web import VKWeb
            return VKWeb(self,user).edit(conversation_id,message_id,body.strip(),expected_body)
        if not conv or conv["source"] != "max":
            raise DeliveryUnavailableError("Редактирование MAX недоступно для этого аккаунта")
        if not self._store.send_enabled(user_id=user) or not self._store.route_allowed(
                user_id=user, source="max", route_id=str(conv["route_id"])):
            raise DeliveryUnavailableError("Изменение сообщений запрещено настройками аккаунта")
        self.require_max_reply_account(conv,user)
        record = self._store.message(source="max", message_id=message_id, user_id=user)
        peer = str(conv.get("peer_id") or conv["sender"])
        prefix = (str(conv["account_ref"])+"|"+peer+":" if str(conv.get("account_ref") or "").startswith("max:") else f"max-{peer}-")
        if not record or record["conversation_id"] != conversation_id or record["direction"] != "outgoing" or not message_id.startswith(prefix):
            raise ValueError("Можно изменять только своё сообщение в этом диалоге")
        raw_id = message_id[len(prefix):]
        if not raw_id.isdigit() or not body.strip():
            raise ValueError("Некорректное сообщение")
        if record["body"] != expected_body:
            raise ValueError("Сообщение уже изменилось. Обновите диалог.")
        client=self.max_client_for(conv,user)
        row = client.edit(chat_id=peer, message_id=raw_id, text=body.strip(), expected_text=expected_body)
        from .max_ingress import message_envelope, _own_id
        from .adapters import inbox_message_from_envelope
        envelope = message_envelope(row, chat_id=peer, own_id=_own_id(client),
                                    kind=str(conv.get("conversation_kind") or "direct"),
                                    reconciliation=True, title=str(conv.get("display_name") or ""))
        if envelope is None:
            raise RuntimeError("MAX не вернул изменённое сообщение")
        envelope["message_id"]=message_id
        self.receive(inbox_message_from_envelope(envelope, received_at=record["received_at"]),
                     route_id=str(conv["route_id"]), user_id=user, account_ref=str(conv.get("account_ref") or "max"))
        return self._store.message(source="max", message_id=message_id, user_id=user)

    def edit_max_message(self, conversation_id: str, *, message_id: str, body: str,
                         expected_body: str, user_id: str | None = None) -> dict:
        """Backward-compatible entry point for the existing MAX edit route."""
        return self.edit_message(conversation_id,message_id=message_id,body=body,
                                 expected_body=expected_body,user_id=user_id)

    def _generator_for(self, user_id: str | None) -> object:
        """BYOK: a user's own endpoint/model/key wins over the server default."""
        resolved = self._store.default_user_id if user_id is None else user_id
        cached = self._user_generators.get(resolved)
        if cached is not None:
            return cached
        settings = self._store.ai_settings(user_id=resolved)
        if settings is None:
            return self._generator
        bridge_url = os.environ.get("USERIO_BYOK_BRIDGE_URL", "").strip()
        bridge_token = os.environ.get("USERIO_BYOK_BRIDGE_TOKEN", "").strip()
        if not bridge_url or not bridge_token:
            return self._generator
        from .adapters import ByokBridgeGenerator

        generator = ByokBridgeGenerator(
            bridge_url=bridge_url, bridge_token=bridge_token,
            endpoint=settings["endpoint"], model=settings["model"], api_key=settings["token"],
        )
        self._user_generators[resolved] = generator
        return generator

    def propose_variants(
        self, conversation_id: str, message: InboxMessage, *, limit: int = 3,
        user_id: str | None = None,
    ) -> list[ReplyDraft]:
        conversation_id = self._store.resolve_conversation_id(conversation_id, user_id=user_id)
        if limit < 1:
            raise ValueError("draft limit must be positive")
        conversation = self._store.conversation(conversation_id, user_id=user_id)
        if conversation is None:
            raise KeyError("conversation not found")
        if self._store.account_ai_disabled(str(conversation.get("account_ref") or ""), user_id=user_id):
            raise ValueError("AI processing is disabled for this account")
        generator = self._generator_for(user_id)
        context_snapshot, current_source = self._store.reply_generation_context(
            conversation_id, source=message.source, message_id=message.message_id, user_id=user_id,
        )
        message = replace(message, body=str(current_source["body"]),
            sender=str(current_source["sender"]), direction=str(current_source["direction"]),
            received_at=float(current_source["received_at"]))
        suggest_variants = getattr(generator, "suggest_variants", None)
        suggest_with_context = getattr(generator, "suggest_with_context", None)
        suggest_with_actors = getattr(generator, "suggest_with_actor_context", None)
        generated: Sequence[str]
        history = self._store.bounded_conversation_context(
            conversation_id, current_message_id=message.message_id,
            user_id=user_id,
        )
        history = [*history, *self._store.owner_messages_after(
            conversation_id, message.message_id, user_id=user_id,
        )]
        image_budget = [_AI_IMAGE_MAX_COUNT]
        current_media = self._hydrate_ai_images([{
            "source": message.source, "message_id": message.message_id,
            "attachments": current_source.get("attachments") or [],
        }], user_id=self._store._user(user_id), image_budget=image_budget)[0]
        message = replace(message, attachments=tuple(
            {**item, "context_role": "latest_message"}
            for item in current_media.get("attachments") or ()
        ))
        history = self._hydrate_ai_images(history, user_id=self._store._user(user_id),
                                         image_budget=image_budget)
        if callable(suggest_with_actors):
            conversation = self._store.conversation(conversation_id, user_id=user_id) or {}
            account = next((a for a in self._store.accounts(user_id=user_id)
                            if a["id"] == conversation.get("account_ref")), {})
            interlocutor = str(conversation.get("display_name") or message.sender)
            if conversation.get("conversation_kind") in {"group", "channel"}:
                rendered_source = next((m for m in conversation.get("messages", [])
                                        if m["message_id"] == message.message_id), {})
                interlocutor = str(rendered_source.get("sender_name") or message.sender)
                for attachment in current_source.get("attachments") or []:
                    if attachment.get("kind") != "telegram_routing":
                        continue
                    try:
                        author = json.loads(str(attachment.get("provider_ref") or "{}"))
                    except (TypeError, ValueError):
                        continue
                    if not isinstance(author, dict):
                        continue
                    name = str(author.get("author_name") or "")
                    if name and (author.get("author_resolved") is True or name != author.get("group_name")):
                        interlocutor = name
                    elif author.get("author_username"):
                        interlocutor = "@" + str(author["author_username"]).lstrip("@")
            generated = suggest_with_actors(conversation_id=conversation_id, latest_message=message,
                history=history, limit=limit, actor_context={
                    "owner_name": str(account.get("display_name") or "")[:320],
                    "owner_account_ref": str(conversation.get("account_ref") or "")[:256],
                    "interlocutor_name": interlocutor[:320],
                    "conversation_name": str(conversation.get("display_name") or "")[:320],
                    "conversation_kind": str(conversation.get("conversation_kind") or ""),
                })
        elif callable(suggest_with_context):
            generated = suggest_with_context(conversation_id=conversation_id, latest_message=message, history=history, limit=limit)
        elif callable(suggest_variants):
            generated = suggest_variants(conversation_id=conversation_id, latest_message=message, limit=limit)
        else:
            generated = [generator.suggest(conversation_id=conversation_id, latest_message=message)]
        bodies = [str(body).strip() for body in generated if str(body).strip()][:limit]
        if not bodies:
            raise ValueError("AI produced no reply variants")
        drafts = [ReplyDraft("draft_" + uuid.uuid4().hex, conversation_id, body, "proposed") for body in bodies]
        for draft in drafts:
            self._persist_reply_draft(draft, user_id=user_id, source_message_id=message.message_id)
            self._store.bind_draft_context(draft.id, conversation_id=conversation_id,
                                           snapshot=context_snapshot, user_id=user_id)
        return drafts

    def _persist_reply_draft(self, draft: ReplyDraft, *, user_id: str | None,
                             source_message_id: str | None = None,
                             reply_anchor: str | None = None) -> None:
        conversation = self._store.conversation(draft.conversation_id, user_id=user_id) or {}
        scoped = getattr(self.telegram_outbox, "source_bound_pair", None)
        account, peer = str(conversation.get("account_ref") or ""), str(conversation.get("peer_id") or "")
        if conversation.get("source") == "telegram" and callable(scoped) and scoped(account, peer):
            if reply_anchor or source_message_id:
                # The relay route is a source-bound reply route: its approval
                # envelope names the source message. An explicitly requested
                # anchor wins over the proposed source.
                self._store.add_source_bound_draft(draft, account_ref=account, peer_id=peer,
                    user_id=user_id, source_message_id=reply_anchor or source_message_id)
            else:
                # A plain message must not be bound to the latest message.
                self._store.add_draft(draft, user_id=user_id)
        elif reply_anchor:
            # Only an explicitly requested and validated reply anchor binds the
            # draft to a source message. An ordinary draft keeps no anchor and
            # stays on the plain send route.
            self._store.add_source_bound_draft(draft, account_ref=account, peer_id=peer,
                user_id=user_id, source_message_id=reply_anchor)
        else:
            self._store.add_draft(draft, user_id=user_id)

    def sync_relay_account(self, *, user_id: str) -> dict:
        sync = getattr(self.telegram_outbox, "sync_into", None)
        if not callable(sync):
            raise DeliveryUnavailableError("account-scoped relay is not configured")
        return sync(self, user_id=user_id)

    def approve(self, draft_id: str, *, user_id: str | None = None,
                schedule_date=None,
                expected_snapshot: dict[str, object] | None = None) -> ReplyDraft:
        resolved_user_id = self._store._user(user_id)
        if not self._store.send_enabled(user_id=resolved_user_id):
            raise DeliveryUnavailableError("outbound delivery is disabled by user policy")
        current_draft = self._store.draft(draft_id, user_id=resolved_user_id)
        if current_draft.status in {"sending", "delivery_unknown"}:
            raise DeliveryUnavailableError(
                "Результат отправки неизвестен. Повтор заблокирован.",
                code="delivery_outcome_unknown")
        try:
            draft = self._store.claim_draft_send(
                draft_id, user_id=resolved_user_id, expected_snapshot=expected_snapshot, schedule_date=schedule_date,
            )
        except ValueError:
            if self._store.draft(draft_id, user_id=resolved_user_id).status in {"sending", "delivery_unknown"}:
                raise DeliveryUnavailableError(
                    "Результат отправки неизвестен. Повтор заблокирован.",
                    code="delivery_outcome_unknown") from None
            raise
        if draft.status == "approved":
            # The draft was already sent. Replaying its stored receipt is the
            # only correct answer: a second send would deliver the message
            # twice.
            return replace(draft, replayed=True)
        attempt_generation = int(self._store.draft_delivery_state(
            draft_id, user_id=resolved_user_id)["generation"])
        try:
            send = self._prepare_claimed_draft(draft, user_id=resolved_user_id,
                                               expected_snapshot=expected_snapshot)
        except Exception:
            self._store.release_reconciled_delivery(
                draft_id, user_id=resolved_user_id,
                expected_generation=attempt_generation, reason="preparation_failed_before_provider_io")
            raise
        # Once a provider may have accepted delivery, a timeout or receipt-store
        # failure is uncertain. Keep the durable claim; never retry blindly.
        try:
            receipt = send()
        except DeliveryNotSubmittedError:
            self._store.release_reconciled_delivery(
                draft_id, user_id=resolved_user_id,
                expected_generation=attempt_generation, reason="provider_preflight_proved_not_submitted")
            raise
        return self._commit_accepted_draft(
            draft_id, receipt, user_id=resolved_user_id,
            expected_attempt_generation=attempt_generation)

    def _commit_accepted_draft(self, draft_id: str, receipt: str, *, user_id: str,
                               expected_attempt_generation: int | None = None) -> ReplyDraft:
        """Persist the existing outbox receipt and run its source mirrors."""
        draft = self._store.draft(draft_id, user_id=user_id)
        conversation_before = self._store.conversation(draft.conversation_id, user_id=user_id) or {}
        if conversation_before.get("source") == "telegram":
            attempt_generation = int(expected_attempt_generation if expected_attempt_generation is not None
                                     else self._store.draft_delivery_state(
                                         draft_id, user_id=user_id)["generation"])
            resolution = self._store.approve_reconciled_delivery(
                draft_id, receipt, user_id=user_id, expected_generation=attempt_generation)
            if resolution["status"] != "approved" or resolution["receipt"] != receipt:
                raise DeliveryUnavailableError(
                    "Provider accepted the Telegram send, but this attempt was superseded; receipt remains in reconciliation.",
                    code="delivery_receipt_superseded")
            approved = self._store.draft(draft_id, user_id=user_id)
        else:
            approved = self._store.approve(draft_id, receipt, user_id=user_id)
        # Persist acceptance first. A read-side outage must not invalidate a
        # real receipt or cause another outbound write. MAX's listener can be
        # delayed, so hydrate this exact sent message before the web refresh.
        conversation = self._store.conversation(approved.conversation_id, user_id=user_id)
        if conversation and conversation['source']=='yandex':
            try:
                from .yandex.web import YandexWeb
                YandexWeb(self,user_id).archive_receipt(conversation,receipt)
            except Exception as error:
                _LOG.warning('Accepted Yandex receipt mirror is pending: %s',type(error).__name__)
        if conversation and conversation['source']=='vk' and str(conversation.get('account_ref') or '').startswith('vk:'):
            try:
                from .account_connections import reconcile_vk_receipt
                reconcile_vk_receipt(self,conversation,receipt,user_id=user_id)
            except Exception as error:
                _LOG.warning('Accepted VK receipt mirror is pending: %s',type(error).__name__)
        if conversation and conversation['source']=='dion' and str(conversation.get('account_ref') or '').startswith('dion:'):
            try:
                from .dion_chat import reconcile_dion_receipt
                reconcile_dion_receipt(self,conversation,receipt,user_id=user_id)
            except Exception as error:
                _LOG.warning('Accepted DION receipt mirror is pending: %s',type(error).__name__)
        if conversation and (str(conversation["source"]) == "gmail"
                             or str(conversation["source"]).startswith("gmail:")):
            try:
                # The letter the mail transport accepted belongs in its own
                # chat. Without this mirror the conversation shows nothing,
                # so the owner cannot see what was sent.
                from .delivery_receipt import read_receipt
                message_id = str(read_receipt(receipt).get("message_id") or "")
                if message_id:
                    peer = str(conversation.get("peer_id") or conversation.get("sender") or "")
                    self.receive(InboxMessage(source=str(conversation["source"]),
                        message_id=message_id, sender=peer, body=approved.body,
                        received_at=time.time(), direction="outgoing",
                        reconciliation=True, peer_id=peer, conversation_kind="direct"),
                        route_id=str(conversation["route_id"]), user_id=user_id,
                        account_ref=str(conversation.get("account_ref") or ""))
            except Exception as error:
                _LOG.warning('Accepted Gmail receipt mirror is pending: %s',type(error).__name__)
        if conversation and conversation["source"] == "max":
            try:
                from .max_ingress import message_envelope, _own_id
                from .adapters import inbox_message_from_envelope
                client=self.max_client_for(conversation,user_id)
                peer = str(conversation.get("peer_id") or conversation["sender"])
                row = client.get_message(chat_id=peer, message_id=receipt)
                if str(row.get("id")) != str(receipt) or str(row.get("sender")) != _own_id(client):
                    raise ValueError("MAX receipt read did not match the sent message")
                envelope = message_envelope(row, chat_id=peer, own_id=_own_id(client),
                    kind=str(conversation.get("conversation_kind") or "direct"),
                    reconciliation=True, title=str(conversation.get("display_name") or ""))
                if envelope is not None:
                    if str(conversation.get('account_ref') or '').startswith('max:'):
                        envelope['message_id']=str(conversation['account_ref'])+'|'+peer+':'+str(row['id'])
                    self.receive(inbox_message_from_envelope(envelope, received_at=float(envelope["received_at"])),
                        route_id=str(conversation["route_id"]), user_id=user_id,
                        account_ref=str(conversation.get("account_ref") or "max"))
            except Exception as error:
                _LOG.warning("Accepted MAX receipt mirror is pending: %s", type(error).__name__)
        return approved

    def reconcile_draft_delivery(self, draft_id: str, *, user_id: str | None = None,
                                 expected_snapshot: dict[str, object] | None = None,
                                 provider_history: bool = False,
                                 connector_available_since: float = 0.0,
                                 automatic: bool = False,
                                 automatic_next_check_at: float | None = None,
                                 automatic_terminal_unknown: bool = False,
                                 expected_generation: int | None = None,
                                 expected_lease_owner: str | None = None) -> dict[str, object]:
        """Reconcile the original Telegram attempt and persist why it changed (or did not)."""
        resolved_user_id = self._store._user(user_id)
        before = self._store.draft_delivery_state(draft_id, user_id=resolved_user_id)
        if before['schedule_date'] is not None:
            return {'resolution':'scheduled' if before['status']=='approved' else 'unknown',
                    'retry_allowed':False,'draft_id':draft_id,'status':before['status'],
                    'schedule_date':before['schedule_date'],'receipt':before['receipt']}
        generation = int(before["generation"] if expected_generation is None else expected_generation)
        if generation != int(before["generation"]):
            result = {"resolution": "unknown", "draft_id": draft_id,
                      "status": before["status"], "reason": "attempt_generation_changed_before_check",
                      "retry_allowed": False, "evidence": {"attempt_id": draft_id,
                                                               "expected_generation": generation,
                                                               "current_generation": before["generation"]}}
        else:
            try:
                result = self._reconcile_draft_delivery_once(
                    draft_id, user_id=resolved_user_id, expected_snapshot=expected_snapshot,
                    provider_history=provider_history,
                    connector_available_since=connector_available_since,
                    expected_generation=generation,
                    expected_lease_owner=expected_lease_owner)
            except Exception as error:
                if not automatic:
                    raise
                retry_after = getattr(error, "retry_after_seconds", None)
                headers = getattr(error, "headers", None)
                if retry_after is None and int(getattr(error, "code", 0) or 0) == 429 and headers is not None:
                    try:
                        retry_after = max(5.0, min(float(headers.get("Retry-After")), 31_536_000.0))
                    except (TypeError, ValueError):
                        retry_after = None
                result = {"resolution": "unknown", "draft_id": draft_id,
                          "status": before["status"], "reason": "provider_check_failed",
                          "error": type(error).__name__, "retry_after_seconds": retry_after,
                          "retry_allowed": False,
                          "evidence": {"attempt_id": draft_id, "read_error_type": type(error).__name__,
                                      "retry_after_seconds": retry_after}}
        current = self._store.draft_delivery_state(draft_id, user_id=resolved_user_id)
        unresolved = str(result.get("resolution")) == "unknown"
        next_check = automatic_next_check_at if automatic and unresolved else None
        retry_after = result.get("retry_after_seconds")
        if automatic and unresolved and retry_after is not None:
            next_check = max(float(next_check or 0.0),
                             time.time() + max(5.0, min(float(retry_after), 31_536_000.0)))
        elif not automatic and unresolved and current["status"] == "sending":
            next_check = before["next_check_at"]
        terminal_unknown = bool(automatic and unresolved and automatic_terminal_unknown
                                and current["status"] == "sending")
        if terminal_unknown:
            result["last_provider_reason"] = str(result.get("reason") or "provider_state_unreported")
            result["reason"] = "automatic_reconciliation_attempts_exhausted"
        audit = self._store.record_draft_delivery_reconciliation(
            draft_id, user_id=resolved_user_id, result=result, automatic=automatic,
            next_check_at=next_check, terminal_unknown=terminal_unknown,
            evidence=result.get("evidence") if isinstance(result.get("evidence"), dict) else {},
            previous_status=str(before["status"]),
            previous_delivery_state=str(before["delivery_state"]),
            expected_generation=generation,
            expected_lease_owner=expected_lease_owner,
        )
        result["status"] = audit["status"]
        if audit["stale"]:
            result["resolution"] = "superseded"
        result["delivery_check"] = audit
        return result

    def _connector_history_reader(self, resolved_user_id: str, account_ref: str, conversation: dict):
        """Fresh native history page via the account-scoped connector, else None."""
        registry = getattr(self, 'connector_registry', None)
        if registry is None:
            return None
        try:
            connector = registry.select(resolved_user_id, account_ref, 'channels.read')
        except Exception:
            return None
        chat_id = str(conversation.get('id') or '')
        from .telegram_delivery_history import connector_history_page

        def reader(*, account_ref, peer_id, limit, before_id):
            return connector_history_page(
                registry.read(resolved_user_id, account_ref, {'chat_id': chat_id}).get('chat') or {},
                account_ref, peer_id)
        return reader

    def _reconcile_draft_delivery_once(self, draft_id: str, *, user_id: str | None = None,
                                       expected_snapshot: dict[str, object] | None = None,
                                       provider_history: bool = False,
                                       connector_available_since: float = 0.0,
                                       expected_generation: int,
                                       expected_lease_owner: str | None) -> dict[str, object]:
        """Resolve one in-flight Telegram delivery without ever replaying it.

        The connector journal binds an attempt to a provider ID or an explicit
        refusal. When inconclusive, fresh account-scoped provider history may
        confirm the exact outgoing payload. History absence never permits retry.

        The result is one of:
        ``delivered``   - the provider message id is known, the draft is approved
        ``not_submitted`` - the connector provably never submitted it, the
                            claim is released and the exact retry is possible
        ``unknown``     - the outcome is still undecided; the claim is kept and
                            a repeat send stays blocked
        """
        resolved_user_id = self._store._user(user_id)
        draft = self._store.draft(draft_id, user_id=resolved_user_id)
        if draft.status == "approved":
            return {"resolution": "delivered", "draft_id": draft.id, "status": draft.status,
                    "receipt": draft.receipt, "retry_allowed": False}
        if draft.status not in {"sending", "delivery_unknown"}:
            raise DeliveryUnavailableError("Этот черновик не находится в отправке.")
        if expected_snapshot is not None and expected_snapshot != {
            "expected_text": draft.body, "expected_chat_id": draft.conversation_id,
            "expected_attachments": [item[0] for item in self._store.draft_attachment_snapshot(draft.id, user_id=resolved_user_id)],
        }:
            raise ValueError("draft_snapshot_conflict")
        conversation = self._store.conversation(draft.conversation_id, user_id=resolved_user_id)
        if conversation is None:
            raise KeyError("conversation not found")
        source = str(conversation.get("source") or "")
        if source != "telegram":
            if (source not in {"vk", "yandex", "matrix", "gmail", "max", "whatsapp", "sms", "chatgpt"}
                    and not source.startswith(("matrix:", "gmail:"))):
                raise DeliveryUnavailableError("У этого канала нет подтверждённого метода сверки.")
            from .provider_readback import original_provider_receipt
            receipt = original_provider_receipt(self, draft, conversation, user_id=resolved_user_id)
            if receipt is None:
                return {"resolution":"unknown", "draft_id":draft.id, "status":draft.status,
                        "reason":"provider_readback_no_exact_match", "retry_allowed":False,
                        "evidence":{"attempt_id":draft.id, "channel":source}}
            applied = self._store.approve_reconciled_delivery(
                draft.id, receipt, user_id=resolved_user_id,
                expected_generation=expected_generation,
                expected_lease_owner=expected_lease_owner,
                expected_text=draft.body,
                expected_conversation_id=draft.conversation_id)
            resolution = "delivered" if applied["applied"] else "unknown"
            return {"resolution":resolution, "draft_id":draft.id,
                    "status":applied["status"],
                    "receipt":applied["receipt"] if resolution=="delivered" else None,
                    "reason":("smtp_accepted_sent_copy_verified" if source == "gmail"
                               or source.startswith("gmail:") else
                               "android_sms_sent_callback" if source == "sms"
                               else "cdp_page_observed" if source == "chatgpt"
                               else "exact_native_provider_receipt")
                              if resolution=="delivered" else "stale_generation_or_lease",
                    "delivery_confirmed":False if source in {"gmail", "sms", "chatgpt"}
                        or source.startswith("gmail:") else resolution=="delivered",
                    "retry_allowed":False,
                    "evidence":{"attempt_id":draft.id, "channel":source}}
        outbox = getattr(self.telegram_outbox, "send_attempt", None)
        account_ref = str(conversation.get("account_ref") or "")
        peer_id = str(conversation.get("peer_id") or "")
        if not callable(outbox):
            # Accounts served by an account-scoped connector have no legacy
            # connector journal: fresh native history decides positively or
            # proves non-submission on its own.
            reader = self._connector_history_reader(resolved_user_id, account_ref, conversation)
            if reader is not None:
                result = self._resolve_by_provider_history(
                    draft, conversation=conversation, account_ref=account_ref, peer_id=peer_id,
                    outbox=reader, resolved_user_id=resolved_user_id,
                    connector_available_since=connector_available_since,
                    expected_generation=expected_generation,
                    expected_lease_owner=expected_lease_owner)
                result['evidence'] = {'attempt_id': draft.id, **result.get('evidence', {})}
                return result
            raise DeliveryUnavailableError("Сверка доставки Telegram недоступна.")
        try:
            record = outbox(draft.id)
        except Exception:
            # The legacy journal is unreadable; an account-scoped connector's
            # fresh native history still decides positively or proves absence.
            fallback = self._connector_history_reader(resolved_user_id, account_ref, conversation)
            if fallback is None:
                raise
            result = self._resolve_by_provider_history(
                draft, conversation=conversation, account_ref=account_ref, peer_id=peer_id,
                outbox=fallback, resolved_user_id=resolved_user_id,
                connector_available_since=connector_available_since,
                expected_generation=expected_generation,
                expected_lease_owner=expected_lease_owner)
            result['evidence'] = {'attempt_id': draft.id, **result.get('evidence', {})}
            return result
        state = str(record.get("state") or "unknown")
        if state == "sent":
            slot = str(record.get("slot") or "?")
            message_id = str(record.get("message_id") or "")
            if not message_id.isdigit():
                self._store.mark_draft_delivery_state(draft.id, "uncertain", user_id=resolved_user_id,
                                                     expected_generation=expected_generation,
                                                     expected_lease_owner=expected_lease_owner)
                return {"resolution": "unknown", "draft_id": draft.id, "status": "sending",
                        "reason": "provider_receipt_incomplete", "retry_allowed": False,
                        "evidence": self._delivery_evidence(record, draft.id)}
            if str(record.get("account_id") or "") != account_ref:
                self._store.mark_draft_delivery_state(draft.id, "uncertain", user_id=resolved_user_id,
                                                     expected_generation=expected_generation,
                                                     expected_lease_owner=expected_lease_owner)
                return {"resolution": "unknown", "draft_id": draft.id, "status": "sending",
                        "reason": "provider_account_mismatch", "retry_allowed": False,
                        "evidence": self._delivery_evidence(record, draft.id)}
            if str(record.get("peer_id") or "") != peer_id:
                self._store.mark_draft_delivery_state(draft.id, "uncertain", user_id=resolved_user_id,
                                                     expected_generation=expected_generation,
                                                     expected_lease_owner=expected_lease_owner)
                return {"resolution": "unknown", "draft_id": draft.id, "status": "sending",
                        "reason": "provider_peer_mismatch", "retry_allowed": False,
                        "evidence": self._delivery_evidence(record, draft.id)}
            receipt = f"telegram-qr:{slot}:{message_id}:{draft.id}"
            if str(record.get("kind") or "send") == "reply":
                anchor = self._store.draft_reply_anchor(draft.id, user_id=resolved_user_id)
                reply_to = str(record.get("reply_to_id") or "")
                topic_id = str(record.get("thread_id") or "")
                if not (anchor and reply_to.isdigit()
                        and str(anchor.get("provider_message_id") or "") == reply_to
                        and str(anchor.get("thread_id") or "") == topic_id):
                    return {"resolution":"unknown", "draft_id":draft.id,
                            "status":draft.status, "reason":"reply_source_binding_missing",
                            "retry_allowed":False, "evidence":self._delivery_evidence(record, draft.id)}
                receipt += f":reply_to:{reply_to}:thread:{topic_id}"
            applied = self._store.approve_reconciled_delivery(
                draft.id, receipt, user_id=resolved_user_id,
                expected_generation=expected_generation,
                expected_lease_owner=expected_lease_owner,
            )
            resolution = "delivered" if applied["status"] == "approved" and applied["receipt"] == receipt else "unknown"
            return {"resolution": resolution, "draft_id": draft.id, "status": applied["status"],
                    "receipt": applied["receipt"] or None,
                    "reason": None if resolution == "delivered" else "attempt_generation_or_state_changed",
                    "retry_allowed": False,
                    "evidence": self._delivery_evidence(record, draft.id)}
        if state == "refused":
            # The connector refused before any provider call, so nothing was
            # submitted and the exact retry stays possible.
            released = self._store.release_reconciled_delivery(
                draft.id, user_id=resolved_user_id,
                expected_generation=expected_generation,
                reason=str(record.get("code") or "refused_before_submission"),
                expected_lease_owner=expected_lease_owner,
            )
            return {"resolution": "not_submitted" if released["applied"] else "unknown",
                    "draft_id": draft.id, "status": released["status"],
                    "reason": str(record.get("code") or "refused_before_submission"),
                    "retry_allowed": bool(released["applied"]),
                    "evidence": self._delivery_evidence(record, draft.id)}
        if provider_history and state in {'absent', 'pending', 'unknown'}:
            reader = self._connector_history_reader(resolved_user_id, account_ref, conversation)
            if reader is None:
                reader = getattr(self.telegram_outbox, 'reconcile_history', None)
                if not callable(reader):
                    raise DeliveryUnavailableError('Сверка истории Telegram недоступна.')
            result = self._resolve_by_provider_history(
                draft, conversation=conversation, account_ref=account_ref, peer_id=peer_id,
                outbox=reader, resolved_user_id=resolved_user_id,
                connector_available_since=connector_available_since,
                expected_generation=expected_generation,
                expected_lease_owner=expected_lease_owner)
            result['evidence'] = {**self._delivery_evidence(record, draft.id),
                                  **result.get('evidence', {})}
            return result
        if state == "absent":
            # Absence is only a point-in-time observation: the original request
            # may still be queued or in flight and journal later. It never
            # releases this claim; only an explicit refused receipt can do so.
            prior_state = self._store.draft_delivery_state(draft.id, user_id=resolved_user_id)["delivery_state"]
            if prior_state not in {"legacy_unknown", "provider_match_unverified"}:
                self._store.mark_draft_delivery_state(draft.id, "legacy_unknown", user_id=resolved_user_id,
                                                     expected_generation=expected_generation,
                                                     expected_lease_owner=expected_lease_owner)
            return {"resolution": "unknown", "draft_id": draft.id, "status": "sending",
                    "reason": "journal_absence_is_not_final_submission_evidence", "retry_allowed": False,
                    "evidence": self._delivery_evidence(record, draft.id)}
        self._store.mark_draft_delivery_state(draft.id, "uncertain", user_id=resolved_user_id,
                                             expected_generation=expected_generation,
                                             expected_lease_owner=expected_lease_owner)
        return {"resolution": "unknown", "draft_id": draft.id, "status": "sending",
                "reason": "provider_outcome_undecided", "retry_allowed": False,
                "evidence": self._delivery_evidence(record, draft.id)}

    @staticmethod
    def _delivery_evidence(record: dict[str, object], attempt_id: str) -> dict[str, object]:
        """Whitelist non-secret fields that explain a provider reconciliation result."""
        allowed = ("state", "epoch", "slot", "account_id", "peer_id", "message_id", "code")
        return {"attempt_id": attempt_id, **{key: record[key] for key in allowed if key in record}}

    def _resolve_by_provider_history(self, draft: ReplyDraft, *, conversation: dict,
                                     account_ref: str, peer_id: str, outbox: Any,
                                     resolved_user_id: str,
                                     connector_available_since: float = 0.0,
                                     expected_generation: int,
                                     expected_lease_owner: str | None) -> dict[str, object]:
        """Accept exact fresh positive evidence; release only on a complete fresh scan without it."""
        from .telegram_delivery_history import resolve_history
        return resolve_history(
            self._store, draft, conversation=conversation, account_ref=account_ref,
            peer_id=peer_id, reader=outbox, user_id=resolved_user_id,
            expected_generation=expected_generation, expected_lease_owner=expected_lease_owner)

    def _prepare_claimed_draft(self, draft: ReplyDraft, *, user_id: str, expected_snapshot=None):
        conversation = self._store.conversation(draft.conversation_id, user_id=user_id)
        if conversation is None:
            raise KeyError("conversation not found")
        user_id = self._store.default_user_id if user_id is None else user_id
        if not self._store.route_allowed(
            user_id=user_id, source=str(conversation["source"]), route_id=str(conversation["route_id"])
        ):
            raise ValueError("route is not assigned to user")
        source = str(conversation["source"])
        if source == 'diagnostic':
            raise DeliveryUnavailableError('Diagnostic chats never select an external outbox/provider.')
        from .connector_draft import prepare as prepare_connector_draft
        scheduled = self._store.draft_delivery_state(draft.id,user_id=user_id)['schedule_date'] is not None
        if self.demo_outbox is not None and user_id == self.demo_outbox.user_id:
            if scheduled or self._store.draft_attachment_snapshot(draft.id, user_id=user_id):
                raise DeliveryUnavailableError('Учебная отправка поддерживает только текст без расписания')
            return self.demo_outbox.prepare(conversation, draft, user_id=user_id, store=self._store)
        if scheduled and source!='telegram':
            raise ValueError('schedule_unsupported')
        connector_send = prepare_connector_draft(self, draft, conversation, user_id, expected_snapshot)
        if connector_send is not None:
            return connector_send
        if scheduled or (source=='telegram' and self._store.draft_attachment_snapshot(draft.id,user_id=user_id)):
            raise ValueError('connector_unavailable')
        if source == 'matrix' or source.startswith('matrix:'):
            raise DeliveryUnavailableError('Matrix connected account is unavailable')
        if source=='yandex':
            raise DeliveryUnavailableError('Yandex connected account is unavailable')
        if source=='vk' and str(conversation.get('account_ref') or '').startswith('vk:'):
            raise DeliveryUnavailableError('VK connected account is unavailable')
        if source=='dion' and str(conversation.get('account_ref') or '').startswith('dion:'):
            from .dion_chat import prepare_dion_reply
            return prepare_dion_reply(self,conversation,draft,user_id=user_id)
        if source == "gmail" or source.startswith("gmail:"):
            raise DeliveryUnavailableError("Gmail account is not configured or does not match source")
        elif str(conversation["source"]).startswith("chatgpt"):
            raise DeliveryUnavailableError("ChatGPT connected account is unavailable")
        elif conversation["source"] == "sms":
            raise DeliveryUnavailableError('SMS account is unavailable')
        elif conversation["source"] == "telegram" and self.telegram_outbox is not None:
            messages = list(conversation["messages"])
            chat_id = str(conversation.get("peer_id") or "")
            account_ref = str(conversation.get("account_ref") or "")
            # The store pins each personal Telegram account to its own
            # connector slot. Send it along so the connector routes by exact
            # identity and can name the real reason for an offline account.
            slot = ""
            if account_ref:
                account = next((item for item in self._store.accounts(user_id=user_id)
                                if str(item["id"]) == account_ref), None)
                ref = str((account or {}).get("credential_ref") or "")
                if ref.startswith("telegram-qr:"):
                    slot = ref.partition(":")[2]
            prepare = getattr(self.telegram_outbox, "prepare_reply", None)
            anchor = self._store.draft_reply_anchor(draft.id, user_id=user_id)
            if callable(prepare):
                scoped = getattr(self.telegram_outbox, "source_bound_pair", None)
                if callable(scoped) and scoped(account_ref, chat_id):
                    if not anchor:
                        # The relay route is a source-bound reply route: it can
                        # only deliver an approved source-bound reply. A plain
                        # message must never be bound to the latest message.
                        raise DeliveryUnavailableError(
                            "This route sends source-bound replies only; prepare an explicit reply anchor",
                            code="relay_requires_reply_anchor")
                elif anchor:
                    # The bridge hands every other pair to a path that cannot
                    # carry the anchor, so it must fail loudly instead of
                    # sending the message without it.
                    raise DeliveryUnavailableError(
                        "This delivery route cannot carry the approved reply anchor",
                        code="reply_anchor_unsupported")
                send = prepare(chat=str(conversation["sender"]), chat_id=chat_id,
                    body=draft.body, draft_id=draft.id, user_id=user_id,
                    conversation_id=draft.conversation_id, slot=slot,
                    account_ref=account_ref)
            else:
                send_kwargs = {
                    'chat': str(conversation["sender"]), 'chat_id': chat_id,
                    'body': draft.body, 'draft_id': draft.id,
                    'account_ref': account_ref, 'slot': slot,
                }
                if anchor:
                    if not _outbox_reply_capable(self.telegram_outbox):
                        raise DeliveryUnavailableError(
                            "This delivery route cannot carry the approved reply anchor",
                            code="reply_anchor_unsupported")
                    send_kwargs['reply_to'] = {
                        'message_id': str(anchor.get('provider_message_id') or ''),
                        'expected_text': str(anchor.get('expected_text') or ''),
                        'thread_id': str(anchor.get('thread_id') or ''),
                    }
                send = partial(self.telegram_outbox.send_reply, **send_kwargs)
            from .connector_contract import ConnectorRegistry, ConnectorError
            from .telegram_approved_connector import TelegramApprovedConnector
            key = account_ref or 'telegram'
            local = ConnectorRegistry({(user_id, key): [TelegramApprovedConnector(send)]})
            connector = local.select(user_id, key, 'reply')
            def send():
                target = {'kind': 'draft', 'conversation_id': draft.conversation_id,
                          'peer_ref': chat_id, 'text': draft.body, 'reply_to': None, 'attachments': []}
                try:
                    return self.connector_registry.execute(user_id, key, 'reply', target,
                        request_id=draft.id, connector=connector)['message_ref']
                except ConnectorError as error:
                    if error.effect == 'none':
                        raise DeliveryNotSubmittedError('connector refused before submission') from None
                    raise
        elif conversation["source"] == "whatsapp" and self.whatsapp_outbox is not None:
            account_ref=str(conversation.get('account_ref') or '')
            personal=':account-' in account_ref
            if personal and not any(a['id']==account_ref and a['enabled'] and 'reply' in a['capabilities']
                    and str(a['credential_ref']).startswith('whatsapp-qr:') for a in self._store.accounts(user_id=user_id)):
                raise DeliveryUnavailableError('Ваш аккаунт WhatsApp недоступен для отправки')
            send = partial(self.whatsapp_outbox.send,
                chat_id=str(conversation.get('peer_id') or conversation["sender"]), text=draft.body,
                **({'user_id':user_id,'account_ref':account_ref,
                    'attempt_id':draft.id} if personal else {})
            )
        else:
            send = partial(self._outbox.send_reply,
                route_id=str(conversation["route_id"]), conversation_id=draft.conversation_id,
                draft_id=draft.id, body=draft.body,
            )
        return send
