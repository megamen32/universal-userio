"""Telegram channel adapter: OpenTele2 chat operations and Telegram resolution."""
from __future__ import annotations

import logging
import os
import re
from io import BytesIO
from collections.abc import AsyncIterator, Mapping
from contextlib import asynccontextmanager
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
from typing import Any, Tuple
from urllib.parse import parse_qs, urlparse

try:  # opentele2 owns the compatible Telethon runtime when installed
    from opentele2.tl import TelegramClient
except ImportError:  # plain Telethon fallback for standalone library use
    from telethon import TelegramClient

from telethon import functions, types, errors
from telethon.errors import (
    ForbiddenError,
    PeerFloodError,
    PeerIdInvalidError,
    UserAlreadyParticipantError,
)
from telethon.errors.rpcerrorlist import UserIsBlockedError, YouBlockedUserError
from telethon.tl.functions.channels import GetParticipantRequest, JoinChannelRequest
from telethon.tl.functions.messages import ImportChatInviteRequest
from telethon.tl.functions.users import GetFullUserRequest
from telethon.tl.types import InputPeerUser

from userio_adapter_sdk import (
    AdapterCapabilities,
    AdapterNotSupported,
    ChatInvalidPeerError,
    ChatMessage,
    ChatOperationError,
    ChatPermissionError,
    ChatPort,
    ChatRateLimitError,
    ChatRef,
    ChatSummary,
    Contact,
    ContactRef,
    DownloadedMedia,
    stable_ref_id,
)
from universal_userio.channels.telegram_contracts import (
    MembershipResult,
    MembershipStatus,
    TelegramAccountRef,
    TelegramIdentityPort,
    TelegramModerationPort,
    TelegramParticipantRef,
    TelegramProfileRef,
    TelegramSourceGroup,
)

logger = logging.getLogger(__name__)


def parse_msg_url(url: str) -> Tuple[str | int, int]:
    """Return ``(chat, message_id)`` parsed from a Telegram message link."""
    url = url.rstrip("/")
    if "/c/" in url:
        parts = url.rsplit("/", 2)
        chat_id = int("-100" + parts[-2])
        msg_id = int(parts[-1])
        return chat_id, msg_id
    parts = url.rsplit("/", 2)
    chat = parts[-2].lstrip("@")
    msg_id = int(parts[-1])
    return chat, msg_id


class TelegramAPI(ChatPort, TelegramIdentityPort, TelegramModerationPort):
    """Wrapper around :class:`TelegramClient` with utility helpers."""

    platform = "telegram"
    capabilities = frozenset(
        {
            "read", "send", "edit", "delete", "media", "typing", "react", "forward", "ack",
            AdapterCapabilities.DOWNLOAD,
            AdapterCapabilities.DOWNLOAD_PREVIEW,
            AdapterCapabilities.UPLOAD,
            AdapterCapabilities.PHOTO_UPLOAD,
            AdapterCapabilities.IDEMPOTENT_UPLOAD,
            AdapterCapabilities.GET_CONTACT,
            AdapterCapabilities.ADD_CONTACT,
            AdapterCapabilities.EDIT_CONTACT,
            AdapterCapabilities.REMOVE_CONTACT,
            AdapterCapabilities.ADD_CONTACT_TO_GROUP,
            AdapterCapabilities.REMOVE_CONTACT_FROM_GROUP,
        }
    )

    def __init__(self, client: TelegramClient, *, projection_evaluator=None) -> None:
        self.client = client
        self._projection_evaluator = projection_evaluator

    @classmethod
    def from_env(cls, env: Mapping[str, str] | None = None, *, projection_evaluator=None) -> "TelegramAPI":
        """Build an adapter from ``USERIO_TELEGRAM_*``/``TG_*`` environment settings."""

        config = telegram_env_config(env)
        return cls(
            TelegramClient(
                config.session,
                config.api_id,
                config.api_hash,
                proxy=config.proxy,
            ),
            **({} if projection_evaluator is None else {"projection_evaluator": projection_evaluator})
        )

    @staticmethod
    def _chat_id(chat: ChatRef | Any) -> Any:
        return getattr(chat, "id", chat)

    @staticmethod
    def _message_id(message: Any) -> int | None:
        if isinstance(message, int):
            return message
        return getattr(message, "id", getattr(message, "message_id", None))

    @classmethod
    def _chat_summary(cls, dialog: Any) -> ChatSummary:
        entity = getattr(dialog, "entity", dialog)
        chat_id = getattr(dialog, "id", getattr(entity, "id", None))
        title = (
            getattr(dialog, "title", None)
            or getattr(entity, "title", None)
            or getattr(entity, "first_name", None)
            or getattr(entity, "username", None)
            or str(chat_id)
        )
        if getattr(entity, "broadcast", False):
            kind = "channel"
        elif getattr(entity, "megagroup", False) or getattr(entity, "group", False):
            kind = "group"
        else:
            kind = "user"
        return ChatSummary(
            chat_id=chat_id,
            title=str(title),
            username=getattr(entity, "username", None),
            kind=kind,
            unread_count=int(getattr(dialog, "unread_count", 0) or 0),
        )

    @classmethod
    def _chat_message(cls, chat_id: Any, raw: Any, *, fallback_text: str = "") -> ChatMessage:
        if isinstance(raw, ChatMessage):
            return raw
        document = getattr(raw, "document", None)
        file_info = getattr(raw, "file", None)
        media_type = (
            getattr(document, "mime_type", None)
            or getattr(file_info, "mime_type", None)
        )
        if getattr(raw, "photo", None) is not None and not media_type:
            media_type = "image/jpeg"
        return ChatMessage(
            chat_id=chat_id,
            message_id=int(getattr(raw, "id", 0)),
            text=getattr(raw, "message", None)
            or getattr(raw, "text", None)
            or fallback_text,
            sender_id=getattr(raw, "sender_id", None),
            date=getattr(raw, "date", None),
            media_type=media_type,
            filename=getattr(file_info, "name", None),
            caption=getattr(raw, "caption", None),
            buttons=tuple(
                tuple(str(getattr(button, "text", "") or "") for button in row)
                for row in (getattr(raw, "buttons", None) or ())
            ),
            out=bool(getattr(raw, "out", False)),
            reply_to_msg_id=getattr(raw, "reply_to_msg_id", None),
        )

    def _read_chat_summary(self, dialog: Any) -> ChatSummary:
        evaluate = getattr(self, "_projection_evaluator", None)
        if evaluate is None:
            return self._chat_summary(dialog)
        from ..telegram_whatsapp_projection import telegram_project_dialog
        return telegram_project_dialog(evaluate, dialog)

    def _read_chat_message(self, chat_id: Any, raw: Any) -> ChatMessage:
        evaluate = getattr(self, "_projection_evaluator", None)
        if evaluate is None or isinstance(raw, ChatMessage):
            return self._chat_message(chat_id, raw)
        from ..telegram_whatsapp_projection import telegram_project_message
        return telegram_project_message(evaluate, chat_id=chat_id, raw=raw)

    async def list_chats(self) -> list[ChatSummary]:
        """List dialogs as provider-neutral chat summaries."""

        dialogs: list[Any] = []
        iterator = getattr(self.client, "iter_dialogs", None)
        if iterator is not None:
            async for dialog in iterator():
                dialogs.append(dialog)
        else:
            result = await self.client.get_dialogs()
            dialogs.extend(result or [])
        return [self._read_chat_summary(dialog) for dialog in dialogs]

    async def read_chat(
        self, chat: ChatRef, limit: int | None = 100
    ) -> list[ChatMessage]:
        """Read recent messages from ``chat`` as immutable DTOs."""

        kwargs = {} if limit is None else {"limit": limit}
        result = await self.client.get_messages(self._chat_id(chat), **kwargs)
        if result is None:
            return []
        values = result if isinstance(result, (list, tuple)) else [result]
        return [self._read_chat_message(self._chat_id(chat), value) for value in values if value]

    async def acknowledge_chat(self, chat: ChatRef) -> None:
        """Acknowledge all currently visible messages in a chat."""

        acknowledge = getattr(self.client, "send_read_acknowledge", None)
        if acknowledge is not None:
            await acknowledge(self._chat_id(chat))

    async def read_message(self, chat: ChatRef, message_id: int) -> ChatMessage | None:
        raw = await self.client.get_messages(self._chat_id(chat), ids=int(message_id))
        if isinstance(raw, (list, tuple)):
            raw = raw[0] if raw else None
        if raw is None:
            return None
        return self._read_chat_message(self._chat_id(chat), raw)

    async def forward_message(
        self, source_chat: ChatRef, message: Any, target_chat: ChatRef
    ) -> ChatMessage:
        """Forward one message while keeping source and destination explicit."""

        message_id = self._message_id(message)
        if message_id is None:
            raise LookupError(f"message id is required: {message!r}")
        source = self._chat_id(source_chat)
        target = self._chat_id(target_chat)
        forward = getattr(self.client, "forward_messages", None)
        if forward is None:
            raise NotImplementedError("Telegram client does not support forwarding")
        try:
            raw = await forward(target, message_id, from_peer=source)
        except TypeError:
            raw = await forward(target, message_id, source)
        if isinstance(raw, (list, tuple)):
            raw = raw[0] if raw else None
        if raw is None:
            return ChatMessage(chat_id=target, message_id=message_id, text="")
        return self._chat_message(target, raw)

    async def _raw_message(self, chat: ChatRef, message: Any) -> Any:
        if not isinstance(message, (int, ChatMessage)) and callable(
            getattr(message, "download_media", None)
        ):
            return message
        message_id = self._message_id(message)
        if message_id is None:
            raise LookupError(f"message id is required: {message!r}")
        raw = await self.client.get_messages(self._chat_id(chat), ids=message_id)
        if isinstance(raw, (list, tuple)):
            raw = raw[0] if raw else None
        if raw is None:
            raise LookupError(f"message not found: {self._chat_id(chat)}/{message_id}")
        return raw

    async def download_media(
        self, chat: ChatRef, message: Any
    ) -> DownloadedMedia:
        """Download message media into an immutable byte DTO."""

        raw = await self._raw_message(chat, message)
        data = await raw.download_media(bytes)
        if data is None:
            raise LookupError(f"media not found: {self._chat_id(chat)}/{self._message_id(raw)}")
        evaluate = getattr(self, "_projection_evaluator", None)
        if evaluate is None:
            document = getattr(raw, "document", None)
            file_info = getattr(raw, "file", None)
            mime_type = (
                getattr(document, "mime_type", None)
                or getattr(file_info, "mime_type", None)
            )
            if getattr(raw, "photo", None) is not None and not mime_type:
                mime_type = "image/jpeg"
            filename = getattr(file_info, "name", None)
        else:
            from ..telegram_whatsapp_projection import telegram_project_media_metadata
            mime_type, filename = telegram_project_media_metadata(evaluate, raw=raw)
        return DownloadedMedia(
            chat_id=self._chat_id(chat),
            message_id=int(self._message_id(raw) or 0),
            data=data,
            mime_type=mime_type,
            filename=filename,
        )

    async def download(self, chat: ChatRef, message: Any) -> DownloadedMedia:
        """Canonical file-download operation; ``download_media`` stays compatible."""

        return await self.download_media(chat, message)

    async def download_preview(self, chat: ChatRef, message: Any) -> DownloadedMedia:
        """Download Telegram's thumbnail, including previews of animated TGS stickers."""
        raw = await self._raw_message(chat, message)
        data = await self.client.download_media(raw, file=bytes, thumb=-1)
        if not data:
            raise LookupError('Media preview is unavailable')
        mime = 'image/webp' if data[:4] == b'RIFF' and data[8:12] == b'WEBP' else 'image/jpeg'
        if data.startswith(b'\x89PNG'):
            mime = 'image/png'
        return DownloadedMedia(chat_id=self._chat_id(chat), message_id=int(self._message_id(raw) or 0),
                               data=data, mime_type=mime)

    async def upload(
        self,
        chat: ChatRef,
        data: bytes,
        *,
        filename: str,
        mime_type: str | None = None,
        caption: str | None = None,
        as_photo: bool = False,
        idempotency_key: str | None = None,
    ) -> ChatMessage:
        """Upload bytes to a chat and return the resulting message DTO."""

        target = self._chat_id(chat)
        if as_photo:
            from .telegram_photo import upload_photo

            return await upload_photo(self.client, target, data, caption=caption or '',
                                      idempotency_key=idempotency_key)
        if idempotency_key is not None:
            raise AdapterNotSupported("idempotent upload currently requires as_photo=True")
        payload = BytesIO(bytes(data))
        payload.name = filename
        kwargs: dict[str, Any] = {"caption": caption or "", "force_document": True}
        if mime_type is not None:
            kwargs["mime_type"] = mime_type
        try:
            raw = await self.client.send_file(target, payload, **kwargs)
        except ForbiddenError as exc:
            raise ChatPermissionError(getattr(exc, "message", str(exc))) from exc
        except PeerIdInvalidError as exc:
            raise ChatInvalidPeerError(str(exc)) from exc
        except PeerFloodError as exc:
            raise ChatRateLimitError(str(exc)) from exc
        if raw is None:
            return ChatMessage(
                chat_id=target, message_id=0, text=caption or "", filename=filename, out=True
            )
        return self._chat_message(target, raw, fallback_text=caption or "")

    @staticmethod
    def _contact_from_entity(entity: Any) -> Contact | None:
        contact_id = getattr(entity, "id", None)
        if contact_id is None:
            return None
        first_name = getattr(entity, "first_name", None)
        last_name = getattr(entity, "last_name", None)
        display_name = " ".join(part for part in (first_name, last_name) if part).strip()
        if not display_name:
            display_name = getattr(entity, "username", None) or str(contact_id)
        return Contact(
            id=contact_id,
            display_name=display_name,
            first_name=first_name,
            last_name=last_name,
            username=getattr(entity, "username", None),
            phone=getattr(entity, "phone", None),
            is_contact=getattr(entity, "contact", None),
        )

    @staticmethod
    def _contact_names(contact: Contact) -> tuple[str, str]:
        if contact.first_name is not None or contact.last_name is not None:
            return contact.first_name or "", contact.last_name or ""
        first, separator, last = contact.display_name.strip().partition(" ")
        return first, last if separator else ""

    async def get_contact(self, contact: ContactRef) -> Contact | None:
        """Resolve a Telegram peer into a provider-neutral contact."""

        try:
            entity = await self.client.get_entity(contact)
        except (ValueError, TypeError, PeerIdInvalidError):
            return None
        return self._contact_from_entity(entity)

    async def _read_address_book(self) -> dict[int, Contact] | None:
        """A full provider GetContacts result, never local entity-cache absence."""
        try:
            result = await self.client(functions.contacts.GetContactsRequest(hash=0))
            refs, users = getattr(result, "contacts", None), getattr(result, "users", None)
            if not isinstance(refs, list) or not isinstance(users, list):
                return None
            ids = [int(item.user_id) for item in refs]
            if any(value <= 0 for value in ids) or len(set(ids)) != len(ids):
                return None
            by_id = {}
            for row in users:
                contact = self._contact_from_entity(row)
                if contact is not None and type(contact.id) is int and contact.id in ids:
                    if contact.id in by_id:
                        return None
                    by_id[contact.id] = contact
            return by_id if set(by_id) == set(ids) else None
        except Exception:
            return None

    @staticmethod
    def _phone_digits(phone) -> str:
        value = str(phone or "")
        return "".join(char for char in value if char.isascii() and char.isdigit())

    async def _counter_mutation(self, verify, mutate):
        """Check exact desired state, write once, then establish actual state.

        A second attempt is allowed only after a failed first response AND a
        full authoritative counter-read proving the same desired state absent.
        Successful ACK plus ambiguous read never dispatches another mutation.
        """
        if await verify() is True:
            return
        for _ in range(2):
            acknowledged = False
            try:
                await mutate()
                acknowledged = True
            except ChatOperationError:
                # A scope conflict must not be replayed as a transport failure.
                raise
            except Exception:
                pass
            observed = await verify()
            if observed is True:
                return
            if observed is None or acknowledged:
                break
        raise ChatOperationError("Telegram mutation readback could not verify the exact requested state")

    async def add_contact(self, contact: Contact) -> Contact:
        """Import by stable phone identity and read back the exact address-book entry."""
        raw_phone=str(contact.phone or "").strip()
        digits = self._phone_digits(raw_phone)
        if not re.fullmatch(r"[+0-9 ()\-.]+",raw_phone) or not 7 <= len(digits) <= 15:
            raise ValueError("Telegram add_contact requires phone")
        phone = "+" + digits
        first_name, last_name = self._contact_names(contact)
        expected = int(contact.id) if contact.id is not None else None
        if expected is not None and expected <= 0:
            raise ValueError("Telegram contact ID is invalid")
        client_id = stable_ref_id(phone)
        observed = None
        async def verify():
            nonlocal observed
            book = await self._read_address_book()
            if book is None:
                return None
            matches = [row for row in book.values() if self._phone_digits(row.phone) == digits]
            if expected is not None and any(row.id != expected for row in matches):
                raise ChatOperationError("Telegram contact identity changed")
            if len(matches) > 1:
                raise ChatOperationError("Telegram contact identity ambiguous")
            row = matches[0] if matches else (book.get(expected) if expected is not None else None)
            if row is not None and (expected is None or row.id == expected):
                # If an owned row hides its phone, the exact acknowledged ID
                # is still sufficient for a name edit; never match a name alone.
                if row.phone and self._phone_digits(row.phone) != digits:
                    raise ChatOperationError("Telegram contact phone identity changed")
                if (row.first_name or "", row.last_name or "") == (first_name, last_name):
                    observed = row
                    return True
            return False
        async def mutate():
            nonlocal expected
            result = await self.client(functions.contacts.ImportContactsRequest(
                contacts=[types.InputPhoneContact(client_id=client_id,phone=phone,
                                                   first_name=first_name,last_name=last_name)]))
            matches = [int(item.user_id) for item in (getattr(result, "imported", ()) or ())
                       if int(item.client_id) == client_id]
            if len(matches) > 1 or (matches and expected is not None and expected != matches[0]):
                raise ChatOperationError("Telegram import receipt identity conflict")
            if matches:
                expected = matches[0]
        await self._counter_mutation(verify, mutate)
        if observed is None:
            raise ChatOperationError("Telegram contact readback unavailable")
        return observed

    async def edit_contact(
        self,
        contact: ContactRef,
        *,
        display_name: str | None = None,
        first_name: str | None = None,
        last_name: str | None = None,
        username: str | None = None,
        phone: str | None = None,
        email: str | None = None,
    ) -> Contact:
        """Update Telegram-local contact names by re-importing its phone record."""

        if username is not None or email is not None:
            raise AdapterNotSupported("Telegram contacts cannot edit username or email")
        current = await self.get_contact(contact)
        if current is None:
            raise LookupError(f"contact not found: {contact!r}")
        if phone is not None and self._phone_digits(phone)!=self._phone_digits(current.phone):
            # Importing a different number may target a different Telegram
            # identity. A name edit cannot change the remote user's phone.
            raise AdapterNotSupported("Telegram contact edit cannot change the provider phone identity")
        if display_name is not None and first_name is None and last_name is None:
            first_name, separator, parsed_last = display_name.strip().partition(" ")
            last_name = parsed_last if separator else ""
        return await self.add_contact(
            Contact(
                id=current.id,
                display_name=display_name if display_name is not None else current.display_name,
                first_name=current.first_name if first_name is None else first_name,
                last_name=current.last_name if last_name is None else last_name,
                username=current.username,
                phone=current.phone if phone is None else phone,
                is_contact=True,
            )
        )

    async def remove_contact(self, contact: ContactRef) -> bool:
        """Remove the exact peer and verify the full address-book counter-read."""
        entity = await self.client.get_entity(contact)
        if not isinstance(entity, types.User):
            raise ChatOperationError("Telegram contact must be a user")
        async def verify():
            book = await self._read_address_book()
            return None if book is None else entity.id not in book
        async def mutate():
            await self.client(functions.contacts.DeleteContactsRequest(id=[entity]))
        await self._counter_mutation(verify, mutate)
        return True

    async def _group_member_state(self, target, member) -> tuple[bool, bool] | None:
        """Return (present, banned) only after exact authoritative participant read."""
        try:
            if isinstance(target, types.Chat):
                result=await self.client(functions.messages.GetFullChatRequest(chat_id=target.id))
                full=getattr(result,"full_chat",None)
                participants=getattr(full,"participants",None)
                if (getattr(full,"id",None)!=target.id
                        or not isinstance(participants,types.ChatParticipants)
                        or participants.chat_id!=target.id):
                    return None
                ids=[int(item.user_id) for item in participants.participants]
                if len(set(ids))!=len(ids) or any(value<=0 for value in ids):
                    return None
                return member.id in ids, False
            if not getattr(target,"megagroup",False):
                return None
            result=await self.client(GetParticipantRequest(target,member))
            row=getattr(result,"participant",None)
            if getattr(row,"user_id",getattr(getattr(row,"peer",None),"user_id",None))!=member.id:
                return None
            kind=type(row).__name__
            if kind=="ChannelParticipantBanned":
                banned=bool(getattr(row.banned_rights,"view_messages",False))
                return not bool(getattr(row,"left",False)) and not banned,banned
            if kind=="ChannelParticipantLeft":
                return False,False
            if kind in {"ChannelParticipant","ChannelParticipantSelf","ChannelParticipantAdmin","ChannelParticipantCreator"}:
                return True,False
            return None
        except errors.UserNotParticipantError:
            return False,False
        except Exception:
            return None

    async def add_contact_to_group(self, contact: ContactRef, group: ChatRef) -> bool:
        """Invite an exact contact; success is an exact member, not the mutation ACK."""
        member = await self.client.get_entity(contact)
        target = await self.client.get_entity(self._chat_id(group))
        if not isinstance(member,types.User):
            raise ChatOperationError("Telegram group participant must be a user")
        if isinstance(target, types.Chat):
            request=functions.messages.AddChatUserRequest(chat_id=target.id,user_id=member,fwd_limit=0)
        elif getattr(target,"megagroup",False):
            request=functions.channels.InviteToChannelRequest(channel=target,users=[member])
        else:
            raise ChatOperationError("Telegram group target is not a group")
        async def verify():
            state=await self._group_member_state(target,member)
            if state is None or state[1]:
                return None
            return state[0]
        async def mutate():
            try:
                await self.client(request)
            except UserAlreadyParticipantError:
                # Still require an exact member read, not only an RPC label.
                pass
        await self._counter_mutation(verify,mutate)
        return True

    async def remove_contact_from_group(self, contact: ContactRef, group: ChatRef) -> bool:
        """Remove an exact member without silently leaving a permanent ban."""
        member = await self.client.get_entity(contact)
        target = await self.client.get_entity(self._chat_id(group))
        if not isinstance(member,types.User):
            raise ChatOperationError("Telegram group participant must be a user")
        if isinstance(target,types.Chat):
            async def verify():
                state=await self._group_member_state(target,member)
                return None if state is None else not state[0]
            async def mutate():
                await self.client(functions.messages.DeleteChatUserRequest(
                    chat_id=target.id,user_id=member,revoke_history=False))
            await self._counter_mutation(verify,mutate)
            return True
        if not getattr(target,"megagroup",False):
            raise ChatOperationError("Telegram group target is not a group")
        original=await self._group_member_state(target,member)
        if original is None:
            raise ChatOperationError("Telegram membership readback unavailable before removal")
        if not original[0]:
            # Never remove a pre-existing, separately imposed ban.
            return True
        async def banned():
            state=await self._group_member_state(target,member)
            return None if state is None else not state[0] and state[1]
        async def ban():
            await self.client(functions.channels.EditBannedRequest(channel=target,participant=member,
                # Even a process failure between the verified ban and unban
                # cannot strand the member under a permanent ban.
                banned_rights=types.ChatBannedRights(
                    until_date=datetime.now(timezone.utc)+timedelta(minutes=5),view_messages=True)))
        await self._counter_mutation(banned,ban)
        async def absent_unbanned():
            state=await self._group_member_state(target,member)
            return None if state is None else not state[0] and not state[1]
        async def unban():
            await self.client(functions.channels.EditBannedRequest(channel=target,participant=member,
                banned_rights=types.ChatBannedRights(until_date=None)))
        # Each of the two provider writes in kick is paired with its own read.
        await self._counter_mutation(absent_unbanned,unban)
        return True

    async def send_message(
        self, chat: ChatRef, text: str, *, reply_to: int | None = None
    ) -> ChatMessage:
        """Send a text message and return its neutral DTO."""

        target = self._chat_id(chat)
        try:
            if reply_to is None:
                raw = await self.client.send_message(target, text)
            else:
                raw = await self.client.send_message(target, text, reply_to=reply_to)
        except ForbiddenError as exc:
            raise ChatPermissionError(getattr(exc, "message", str(exc))) from exc
        except PeerIdInvalidError as exc:
            raise ChatInvalidPeerError(str(exc)) from exc
        except PeerFloodError as exc:
            raise ChatRateLimitError(str(exc)) from exc
        if raw is None:
            return ChatMessage(chat_id=target, message_id=0, text=text)
        return self._chat_message(target, raw, fallback_text=text)

    async def delete_message(self, chat: ChatRef, message: Any) -> bool:
        """Delete one message and report whether the provider accepted it."""

        target = self._chat_id(chat)
        message_id = self._message_id(message)
        if message_id is None:
            raise LookupError(f"message id is required: {message!r}")
        delete = getattr(self.client, "delete_messages", None)
        if delete is not None:
            result = await delete(target, [message_id])
            return True if result is None else bool(result)
        raw = await self._raw_message(chat, message)
        await raw.delete()
        return True

    async def edit_message(
        self, chat: ChatRef, message: Any, text: str
    ) -> ChatMessage:
        """Edit one message and return the updated neutral DTO."""

        target = self._chat_id(chat)
        message_id = self._message_id(message)
        if message_id is None:
            raise LookupError(f"message id is required: {message!r}")
        edit = getattr(self.client, "edit_message", None)
        if edit is not None:
            raw = await edit(target, message_id, text)
        else:
            raw = await self._raw_message(chat, message)
            raw = await raw.edit(text)
        if raw is None:
            return ChatMessage(chat_id=target, message_id=message_id, text=text)
        return self._chat_message(target, raw, fallback_text=text)

    async def react(self, chat: ChatRef, message: Any, emoji: str) -> None:
        """Add one emoji reaction to a message."""

        target = self._chat_id(chat)
        raw = message
        if not callable(getattr(raw, "react", None)):
            raw = await self._raw_message(chat, message)
        react = getattr(raw, "react", None)
        if callable(react):
            await react(emoji)
            return
        message_id = self._message_id(raw)
        if message_id is None:
            raise LookupError(f"message id is required: {message!r}")
        await self.client(
            functions.messages.SendReactionRequest(
                peer=target,
                msg_id=message_id,
                reaction=[types.ReactionEmoji(emoticon=emoji)],
            )
        )

    async def send_sticker(self, chat: ChatRef, file_path: str, alt: str = "🙂") -> ChatMessage:
        """Send a local sticker file (.webp static) to the chat."""

        target = self._chat_id(chat)
        try:
            raw = await self.client.send_file(
                target,
                file_path,
                attributes=[
                    types.DocumentAttributeSticker(
                        alt=alt, stickerset=types.InputStickerSetEmpty()
                    )
                ],
                force_document=False,
            )
        except ForbiddenError as exc:
            raise ChatPermissionError(getattr(exc, "message", str(exc))) from exc
        except PeerIdInvalidError as exc:
            raise ChatInvalidPeerError(str(exc)) from exc
        except PeerFloodError as exc:
            raise ChatRateLimitError(str(exc)) from exc
        fallback_text = f"[sticker {alt}]"
        if raw is None:
            return ChatMessage(chat_id=target, message_id=0, text=fallback_text)
        return self._chat_message(target, raw, fallback_text=fallback_text)

    @asynccontextmanager
    async def typing(self, chat: ChatRef):
        """Keep the provider's typing indicator active for the context body."""

        action = getattr(self.client, "action", None)
        if action is None:
            yield
            return
        async with action(self._chat_id(chat), "typing"):
            yield

    async def join_channel(self, link: str) -> bool:
        """Join only after a negative read, and verify the actual membership."""
        if link.startswith("tg://join?"):
            invite=parse_qs(urlparse(link).query).get("invite",[""])[0]
        elif "+" in link or "joinchat" in link:
            invite=link.rsplit("/",1)[-1].split("+")[-1]
        else:
            username=link.rsplit("/",1)[-1].lstrip("@")
            if not username:
                return False
            try:
                return (await self.request_membership(username)).status is MembershipStatus.JOINED
            except ChatOperationError:
                return False
        if not invite:
            return False
        async def verify():
            try:
                info=await self.client(functions.messages.CheckChatInviteRequest(hash=invite))
                if isinstance(info,types.ChatInviteAlready):
                    return True
                if isinstance(info,types.ChatInvite):
                    return False
                return None
            except Exception:
                return None
        before=await verify()
        if before is None:
            return False  # an unreadable invite is not proof of non-membership
        if before is True:
            return True
        for _ in range(2):
            acknowledged=False;requested=False
            try:
                await self.client(ImportChatInviteRequest(invite));acknowledged=True
            except Exception as exc:
                requested=type(exc).__name__=="InviteRequestSentError"
            after=await verify()
            if after is True:
                return True
            if after is None or requested or acknowledged:
                return False
            # Only an exact negative invite counter-read permits one reapply.
        return False

    async def click_button(
        self, chat: ChatRef, message: Any, row: int, column: int
    ) -> ChatMessage | None:
        """Click one provider button and map the resulting message."""

        raw = await self._raw_message(chat, message)
        click = getattr(raw, "click", None)
        if click is None:
            return None
        result = await click(row, column)
        if result is None:
            result = raw
        return self._chat_message(self._chat_id(chat), result)

    @staticmethod
    def _profile_from_entity(entity: Any, *, about: str | None = None) -> TelegramProfileRef | None:
        # Telegram usernames can identify users, bots, groups, or channels.
        # A provider-neutral participant profile represents a user only; if a
        # channel is coerced into this DTO, downstream code can accidentally
        # reinterpret its id/access_hash as InputPeerUser.
        if not isinstance(entity, types.User):
            return None
        user_id = getattr(entity, "id", None)
        if user_id is None:
            return None
        return TelegramProfileRef(
            user_id=int(user_id),
            username=getattr(entity, "username", None),
            access_hash=getattr(entity, "access_hash", None),
            first_name=getattr(entity, "first_name", None),
            last_name=getattr(entity, "last_name", None),
            about=about if about is not None else getattr(entity, "about", None),
        )

    async def get_account(self) -> TelegramAccountRef:
        """Return the current writer identity without exposing a raw entity."""

        account = await self.client.get_me()
        return TelegramAccountRef(
            user_id=int(account.id),
            username=getattr(account, "username", None),
            first_name=getattr(account, "first_name", None),
            last_name=getattr(account, "last_name", None),
        )

    async def get_profile(
        self, participant: TelegramParticipantRef | str | int
    ) -> TelegramProfileRef | None:
        """Resolve a profile and map the optional full-user details."""

        if isinstance(participant, TelegramParticipantRef):
            target: Any = participant.username or participant.user_id
        else:
            target = participant
        entity = await self.client.get_entity(target)
        if not isinstance(entity, types.User):
            return None
        about = getattr(entity, "about", None)
        request = getattr(self.client, "__call__", None)
        if callable(request):
            try:
                full = await request(GetFullUserRequest(entity.id))
                full_user = getattr(full, "full_user", full)
                about = getattr(full_user, "about", about)
            except Exception:
                logger.debug("Failed to fetch full profile for %s", target, exc_info=True)
        return self._profile_from_entity(entity, about=about)

    async def ensure_membership(self, source_group: TelegramSourceGroup) -> bool:
        """Ensure writer membership only when provenance requires it."""

        if not source_group.membership_required:
            return True
        link = source_group.invite_link or source_group.public_link
        if not link:
            return False
        return await self.join_channel(link)

    async def resolve_participant(
        self,
        participant: TelegramParticipantRef,
        *,
        source_group: TelegramSourceGroup | None = None,
        message_link: str | None = None,
    ) -> TelegramProfileRef | None:
        """Resolve a participant after satisfying its source-group prerequisite."""

        if source_group is not None and not await self.ensure_membership(source_group):
            return None
        if participant.username:
            try:
                return await self.get_profile(participant.username)
            except Exception:
                logger.debug("Failed to resolve participant @%s", participant.username, exc_info=True)
        if message_link:
            try:
                chat, mid = parse_msg_url(message_link)
                raw = await self.client.get_messages(chat, ids=int(mid))
                if raw:
                    sender = await raw.get_sender()
                    profile = self._profile_from_entity(sender)
                    if profile is not None:
                        return profile
            except Exception:
                logger.debug("Failed to resolve participant from %s", message_link, exc_info=True)
        try:
            return await self.get_profile(participant.user_id)
        except Exception:
            logger.debug("Failed to resolve participant id %s", participant.user_id, exc_info=True)
            return None

    async def can_message(self, peer: Any) -> tuple[bool, str | None]:
        if isinstance(peer, TelegramParticipantRef):
            if peer.access_hash is not None:
                peer = InputPeerUser(peer.user_id, peer.access_hash)
            else:
                peer = peer.username or peer.user_id
        return await can_message(self.client, peer)

    @staticmethod
    def _membership_from_error(channel: str, exc: Exception) -> MembershipResult:
        text = str(exc)
        if "USER_BANNED_IN_CHANNEL" in text or type(exc).__name__=="UserBannedInChannelError":
            status=MembershipStatus.BANNED
        elif "requested to join this chat" in text or type(exc).__name__=="InviteRequestSentError":
            status=MembershipStatus.REQUESTED
        elif isinstance(exc,errors.UserNotParticipantError):
            status=MembershipStatus.NOT_SUBSCRIBED
        else:
            raise ChatOperationError("Telegram membership readback unavailable") from exc
        return MembershipResult(channel=channel,status=status)

    async def _inspect_membership_entity(self,channel,entity,actor_id) -> MembershipResult:
        try:
            actor=await self.client.get_me()
            if actor.id!=actor_id:
                raise ChatOperationError("Telegram membership actor changed")
            read=await self.client(GetParticipantRequest(entity,"me"))
            row=getattr(read,"participant",None)
            if getattr(row,"user_id",getattr(getattr(row,"peer",None),"user_id",None))!=actor_id:
                raise ChatOperationError("Telegram membership readback identity mismatch")
            kind=type(row).__name__
            if kind=="ChannelParticipantBanned":
                status=MembershipStatus.BANNED if bool(getattr(row.banned_rights,"view_messages",False)) else (
                    MembershipStatus.NOT_SUBSCRIBED if getattr(row,"left",False) else MembershipStatus.JOINED)
            elif kind=="ChannelParticipantLeft":
                status=MembershipStatus.NOT_SUBSCRIBED
            elif kind in {"ChannelParticipant","ChannelParticipantSelf","ChannelParticipantAdmin","ChannelParticipantCreator"}:
                status=MembershipStatus.JOINED
            else:
                raise ChatOperationError("Telegram membership readback incomplete")
            return MembershipResult(channel=channel,status=status)
        except ChatOperationError:
            raise
        except Exception as exc:
            return self._membership_from_error(channel,exc)

    async def inspect_membership(self, channel: str) -> MembershipResult:
        try:
            entity=await self.client.get_entity(channel)
            actor=await self.client.get_me()
        except Exception as exc:
            return self._membership_from_error(channel,exc)
        return await self._inspect_membership_entity(channel,entity,actor.id)

    async def request_membership(self, channel: str) -> MembershipResult:
        # Keep the resolved peer and actor across both mutation and counter-read.
        # A reassigned username must not let us verify a different channel.
        try:
            entity=await self.client.get_entity(channel)
            actor=await self.client.get_me()
        except Exception as exc:
            raise ChatOperationError("Telegram join target could not be resolved") from exc
        current=await self._inspect_membership_entity(channel,entity,actor.id)
        if current.status is not MembershipStatus.NOT_SUBSCRIBED:
            return current
        for _ in range(2):
            acknowledged=False;requested=False
            try:
                await self.client(JoinChannelRequest(entity));acknowledged=True
            except Exception as exc:
                try:
                    disposition=self._membership_from_error(channel,exc)
                    requested=disposition.status is MembershipStatus.REQUESTED
                    if disposition.status is MembershipStatus.BANNED:
                        return disposition
                except ChatOperationError:
                    pass
            current=await self._inspect_membership_entity(channel,entity,actor.id)
            if current.status is not MembershipStatus.NOT_SUBSCRIBED:
                return current
            if requested:
                return MembershipResult(channel=channel,status=MembershipStatus.REQUESTED)
            if acknowledged:
                break
        raise ChatOperationError("Telegram join readback did not confirm membership")

    @staticmethod
    def _telegram_context(manager: "DialogueManager") -> dict[str, Any]:
        target = manager.channel_data.get("target") or {}
        return target.get("telegram") or manager.channel_data.get("telegram") or {}

    async def ensure_admin(self, manager: "DialogueManager") -> None:
        """Compatibility facade over the provider-neutral identity methods.

        The application still asks the adapter to populate legacy manager
        fields, but all provider-specific resolution stays in this adapter.
        """

        context = self._telegram_context(manager)
        if str(manager.admin).startswith("@") and not context:
            return
        source_group = None
        participant_ref = None
        message_link = manager.channel_data.get("msg_url")
        if context:
            try:
                source_group = TelegramSourceGroup.model_validate(context.get("source_group") or {})
                participant_ref = TelegramParticipantRef.model_validate(context.get("participant") or {})
            except Exception:
                logger.exception("Invalid Telegram target context while resolving %s", manager.admin)
                return
            expected_writer_id = context.get("writer_account_id")
            if expected_writer_id is not None:
                try:
                    writer = await self.get_account()
                except Exception:
                    logger.error("Cannot resolve participant: writer identity is unavailable")
                    return
                if writer.user_id != expected_writer_id:
                    logger.error(
                        "Cannot resolve participant: expected writer %s, got %s",
                        expected_writer_id,
                        writer.user_id,
                    )
                    return
        else:
            try:
                participant_ref = TelegramParticipantRef(
                    user_id=int(manager.admin),
                )
            except (TypeError, ValueError):
                profile = await self.get_profile(str(manager.admin).lstrip("@"))
                if profile is None:
                    return
                participant_ref = TelegramParticipantRef(
                    user_id=profile.user_id,
                    username=profile.username,
                    access_hash=profile.access_hash,
                )

        profile = await self.resolve_participant(
            participant_ref,
            source_group=source_group,
            message_link=message_link,
        )
        if profile is None or profile.access_hash is None:
            logger.error("Cannot resolve Telegram participant %s", manager.admin)
            return

        manager.resolved_participant = profile
        manager.input_peer = InputPeerUser(profile.user_id, profile.access_hash)
        manager.admin = profile.username or str(profile.user_id)
        manager.access_hash = profile.access_hash
        manager.channel_data.setdefault(
            "full_name", " ".join(filter(None, [profile.first_name, profile.last_name]))
        )


async def can_message(
    client: TelegramClient, peer: InputPeerUser | int | str
) -> tuple[bool, str | None]:
    """Check if the bot can send messages to ``peer``.

    Returns ``(ok, reason)`` where ``reason`` is one of
    ``blocked_by_peer``, ``privacy_restricted``, ``write_forbidden``,
    ``user_deleted``, ``peer_invalid`` or ``other``.
    """
    if not callable(getattr(client, "__call__", None)):
        return True, None
    try:
        await client(
            functions.messages.SetTypingRequest(
                peer=peer, action=types.SendMessageTypingAction()
            )
        )
        return True, None
    except (UserIsBlockedError,YouBlockedUserError):
        return False, "blocked_by_peer"
    except errors.UserPrivacyRestrictedError:
        return False, "privacy_restricted"
    except errors.ChatWriteForbiddenError:
        return False, "write_forbidden"
    except errors.InputUserDeactivatedError:
        return False, "user_deleted"
    except errors.PeerIdInvalidError:
        return False, "peer_invalid"
    except errors.RPCError:
        return False, "other"


@dataclass(frozen=True, slots=True)
class TelegramEnvConfig:
    """Telegram client settings resolved from environment variables."""

    api_id: int
    api_hash: str
    session: str
    proxy: dict[str, object] | None


def _proxy_spec(url: str | None) -> dict[str, object] | None:
    """Convert a proxy URL (optionally with userinfo) into a Telethon proxy dict."""

    if not url:
        return None
    parsed = urlparse(url)
    if not parsed.hostname or parsed.port is None:
        return None
    scheme = parsed.scheme.lower()
    if scheme == "socks5h":
        scheme = "socks5"
    spec: dict[str, object] = {
        "proxy_type": scheme,
        "addr": parsed.hostname,
        "port": parsed.port,
        "rdns": True,
    }
    if parsed.username:
        spec["username"] = parsed.username
    if parsed.password:
        spec["password"] = parsed.password
    return spec


def telegram_env_config(env: Mapping[str, str] | None = None) -> TelegramEnvConfig:
    """Resolve Telegram settings from ``USERIO_TELEGRAM_*`` with ``TG_*`` fallbacks."""

    source: Mapping[str, str] = os.environ if env is None else env

    def pick(*names: str) -> str | None:
        for name in names:
            value = source.get(name)
            if value:
                return value
        return None

    api_id = pick("USERIO_TELEGRAM_API_ID", "TG_API_ID")
    api_hash = pick("USERIO_TELEGRAM_API_HASH", "TG_API_HASH")
    session = pick("USERIO_TELEGRAM_SESSION", "TG_SESSION")
    missing = [
        label
        for label, value in (
            ("api_id", api_id),
            ("api_hash", api_hash),
            ("session", session),
        )
        if not value
    ]
    if missing:
        raise ValueError(
            "Telegram env config incomplete, missing: "
            + ", ".join(missing)
            + "; set USERIO_TELEGRAM_API_ID/API_HASH/SESSION"
            " or TG_API_ID/API_HASH/SESSION"
        )
    return TelegramEnvConfig(
        api_id=int(api_id),
        api_hash=str(api_hash),
        session=str(session),
        proxy=_proxy_spec(pick("USERIO_TELEGRAM_PROXY", "TG_PROXY")),
    )
