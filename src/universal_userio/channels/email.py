"""Email channel adapter: SMTP send plus IMAP read (spec Phase 3).

Two transports exist for email: the Himalaya CLI outbox (Gmail, service side)
and this stdlib ``smtp-imap`` channel usable in-process from any project.
Capabilities: ``read``, ``send``, ``media``; everything else raises
:class:`AdapterNotSupported`.
"""

from __future__ import annotations

import asyncio
import hashlib
import json
import os
import re
import shlex
import subprocess

try:
    import tomllib  # Python 3.11+
except ModuleNotFoundError:  # pragma: no cover
    import tomli as tomllib  # type: ignore[no-redef]
from pathlib import Path as _Path
from collections.abc import Mapping
from dataclasses import dataclass
from datetime import datetime
from email import message_from_bytes, policy
from email.message import EmailMessage
from email.utils import formatdate, getaddresses, make_msgid, parseaddr, parsedate_to_datetime
from typing import Any

from userio_adapter_sdk import (
    AdapterNotSupported,
    ChatMessage,
    ChatRef,
    ChatSummary,
    DownloadedMedia,
    MessageRef,
)


@dataclass(frozen=True, slots=True)
class EmailEnvConfig:
    """SMTP/IMAP settings resolved from ``USERIO_SMTP_*``/``USERIO_IMAP_*``."""

    smtp_host: str
    smtp_port: int
    smtp_user: str
    smtp_password: str
    imap_host: str
    imap_port: int
    imap_user: str
    imap_password: str
    sender: str

    @property
    def smtp_ssl(self) -> bool:
        return self.smtp_port == 465

    @property
    def imap_ssl(self) -> bool:
        return self.imap_port == 993


def email_env_config(env: Mapping[str, str] | None = None) -> EmailEnvConfig:
    """Resolve email settings; the password may be shared via ``USERIO_EMAIL_PASSWORD``."""

    source: Mapping[str, str] = os.environ if env is None else env

    def pick(*names: str) -> str | None:
        for name in names:
            value = source.get(name)
            if value:
                return value
        return None

    smtp_host = pick("USERIO_SMTP_HOST")
    imap_host = pick("USERIO_IMAP_HOST", "USERIO_SMTP_HOST")
    smtp_user = pick("USERIO_SMTP_USER", "USERIO_EMAIL_ADDRESS")
    imap_user = pick("USERIO_IMAP_USER", "USERIO_EMAIL_ADDRESS", "USERIO_SMTP_USER")
    shared_password = pick("USERIO_EMAIL_PASSWORD")
    smtp_password = pick("USERIO_SMTP_PASSWORD") or shared_password
    imap_password = pick("USERIO_IMAP_PASSWORD") or shared_password
    missing = [
        label
        for label, value in (
            ("smtp_host", smtp_host),
            ("smtp_user", smtp_user),
            ("smtp_password", smtp_password),
            ("imap_host", imap_host),
            ("imap_user", imap_user),
            ("imap_password", imap_password),
        )
        if not value
    ]
    if missing:
        raise ValueError(
            "Email env config incomplete, missing: "
            + ", ".join(missing)
            + "; set USERIO_SMTP_HOST/USER/PASSWORD, USERIO_IMAP_HOST/USER/PASSWORD"
            " (or the shared USERIO_EMAIL_ADDRESS + USERIO_EMAIL_PASSWORD)"
        )
    return EmailEnvConfig(
        smtp_host=str(smtp_host),
        smtp_port=int(pick("USERIO_SMTP_PORT") or "587"),
        smtp_user=str(smtp_user),
        smtp_password=str(smtp_password),
        imap_host=str(imap_host),
        imap_port=int(pick("USERIO_IMAP_PORT") or "993"),
        imap_user=str(imap_user),
        imap_password=str(imap_password),
        sender=str(pick("USERIO_EMAIL_ADDRESS") or smtp_user),
    )


def _single_message_id(values: list[str]) -> str | None:
    """Keep one exact RFC822 ID; missing/multi-parent/ambiguous headers have no inferred link."""
    if len(values) != 1 or len(values[0]) > 998:
        return None
    match = re.fullmatch(r'\s*(<[^<>\s]+>)\s*', values[0])
    return match.group(1) if match else None


def _parse_email_message(uid: int, raw: bytes) -> dict[str, Any]:
    """Parse one RFC822 message into a plain row for the channel."""

    mail = message_from_bytes(raw)
    sender = parseaddr(str(mail.get("From", "")))[1]
    subject = str(mail.get("Subject", ""))
    date: datetime | None = None
    try:
        date = parsedate_to_datetime(str(mail.get("Date", "")))
    except (TypeError, ValueError):
        date = None
    body = ""
    attachments: list[tuple[str, str, bytes]] = []
    if mail.is_multipart():
        for part in mail.walk():
            filename = part.get_filename()
            if filename:
                attachments.append(
                    (
                        filename,
                        part.get_content_type(),
                        part.get_payload(decode=True) or b"",
                    )
                )
            elif part.get_content_type() == "text/plain" and not body:
                body = (part.get_payload(decode=True) or b"").decode(errors="replace")
    elif mail.get_content_type() == "text/plain":
        body = (mail.get_payload(decode=True) or b"").decode(errors="replace")
    return {
        "uid": uid,
        "sender": sender,
        "recipients": [address for _name, address in getaddresses(mail.get_all("To", []))],
        "message_id": str(mail.get("Message-ID", "")),
        "in_reply_to": _single_message_id([str(value) for value in mail.get_all('In-Reply-To', [])]),
        "subject": subject,
        "date": date,
        "body": body,
        "attachments": attachments,
    }


def _quote_mailbox(mailbox: str) -> str:
    """IMAP SELECT needs quoted mailbox names with spaces or slashes."""

    if mailbox.startswith('"') and mailbox.endswith('"'):
        return mailbox
    escaped = mailbox.replace("\\", "\\\\").replace('"', '\\"')
    return f'"{escaped}"'


def _valid_receipt_message_id(value: Any) -> bool:
    if not isinstance(value, str) or not 3 <= len(value) <= 512:
        return False
    if not (value.startswith("<") and value.endswith(">")):
        return False
    identity = value[1:-1]
    return "@" in identity and not any(
        c.isspace() or ord(c) < 32 or ord(c) == 127 or c in '<>"\\'
        for c in identity
    )


def _sent_mailbox_argument(rows: list) -> bytes | None:
    # IMAP LIST returns special-use attributes and the original quoted mailbox
    # name. Never infer Sent from a user folder's name alone.
    candidates = []
    for row in rows:
        if not isinstance(row, bytes) or len(row) > 1024:
            continue
        match = re.fullmatch(rb'\(([^)]*)\) +(?:"[^"]*"|NIL) +(.+)', row)
        if not match or b"\\sent" not in match.group(1).lower().split():
            continue
        mailbox = match.group(2)
        if not mailbox or len(mailbox) > 512 or any(c < 32 or c == 127 for c in mailbox):
            continue
        if mailbox.startswith(b'"'):
            if not re.fullmatch(rb'"(?:[^"\\]|\\["\\])*"', mailbox):
                continue
        elif any(c in b' (){}"\\' for c in mailbox):
            continue
        candidates.append(mailbox)
    return candidates[0] if len(candidates) == 1 else None


# REMOVE_AFTER 2027-02-28: replace the Python SMTP/IMAP transport with the Rust mail adapter;
# preserve accepted DATA evidence, native Sent UID readback and attachment limits.
class SmtpImapTransport:
    """Blocking stdlib SMTP/IMAP transport; :class:`EmailChannel` runs it in a thread."""

    def __init__(self, config: EmailEnvConfig, *, timeout: float = 30.0) -> None:
        self.config = config
        self.timeout = timeout

    def _smtp(self):
        import smtplib
        from ssl import create_default_context

        if self.config.smtp_ssl:
            server = smtplib.SMTP_SSL(
                self.config.smtp_host, self.config.smtp_port, timeout=self.timeout
            )
        else:
            server = smtplib.SMTP(
                self.config.smtp_host, self.config.smtp_port, timeout=self.timeout
            )
            server.starttls(context=create_default_context())
        if self.config.smtp_password:
            server.login(self.config.smtp_user, self.config.smtp_password)
        return server

    def _imap(self):
        import imaplib
        from ssl import create_default_context

        if self.config.imap_ssl:
            client = imaplib.IMAP4_SSL(
                self.config.imap_host, self.config.imap_port, timeout=self.timeout
            )
        else:
            client = imaplib.IMAP4(self.config.imap_host, self.config.imap_port, timeout=self.timeout)
            client.starttls(create_default_context())
        client.login(self.config.imap_user, self.config.imap_password)
        return client

    def send(self, *, recipient: str, body: str, subject: str, in_reply_to: str | None = None,
             message_id: str | None = None) -> str:
        """Send one plain-text email and return its Message-ID header."""

        if message_id is not None and not _valid_receipt_message_id(message_id):
            raise ValueError("Invalid explicit email Message-ID")
        message = EmailMessage()
        message["From"] = self.config.sender
        message["To"] = recipient
        message["Subject"] = subject
        message["Message-ID"] = message_id if message_id is not None else make_msgid()
        message["Date"] = formatdate(localtime=False)
        if in_reply_to:
            message["In-Reply-To"] = in_reply_to
            message["References"] = in_reply_to
        message.set_content(body)
        server = self._smtp()
        try:
            server.send_message(message)
        finally:
            try:
                server.quit()
            except Exception:
                # A cleanup failure cannot erase an accepted DATA result, nor
                # override the actual submission exception if DATA failed.
                try:
                    server.close()
                except Exception:
                    pass
        return str(message["Message-ID"])

    def read_sent_by_message_id(self, message_id: str, *, allow_self_inbox: bool = False) -> dict[str, Any] | None:
        """Positive evidence only: native Sent or explicitly self-addressed Inbox, read-only."""
        if not _valid_receipt_message_id(message_id):
            raise ValueError("Invalid email Message-ID")
        client = self._imap()
        try:
            status, folders = client.list()
            if status != "OK" or not isinstance(folders, list):
                raise RuntimeError("IMAP Sent inventory unavailable")
            mailbox = _sent_mailbox_argument(folders)
            if mailbox is None:
                if not allow_self_inbox:
                    return None
                # A provider without native Sent can still expose a self-send
                # in Inbox. Selection, search and fetch are all read-only.
                mailbox = b"INBOX"
            status, _ = client.select(mailbox, readonly=True)
            if status != "OK":
                raise RuntimeError("IMAP Sent mailbox unavailable")
            status, data = client.uid("search", None, f'(HEADER Message-ID "{message_id}")')
            if status != "OK":
                raise RuntimeError("IMAP Sent lookup unavailable")
            if not data or not isinstance(data[0], bytes):
                return None
            uids = data[0].split()
            if len(uids) != 1 or not re.fullmatch(rb'[1-9][0-9]{0,19}', uids[0]):
                return None
            uid = uids[0]
            status, parts = client.uid("fetch", uid, "(UID BODY.PEEK[])")
            if status != "OK":
                raise RuntimeError("IMAP Sent read unavailable")
            payloads = [item for item in parts or [] if isinstance(item, tuple)
                        and len(item) == 2 and all(isinstance(part, bytes) for part in item)]
            if len(payloads) != 1:
                return None
            metadata = b" ".join(p[0] if isinstance(p, tuple) and p and isinstance(p[0], bytes)
                                else p for p in parts or []
                                if isinstance(p, bytes) or isinstance(p, tuple) and p and isinstance(p[0], bytes))
            if set(re.findall(rb'\bUID +([0-9]+)\b', metadata)) != {uid}:
                return None
            raw = payloads[0][1]
            if len(raw) > 512 * 1024:
                return None
            mail = message_from_bytes(raw, policy=policy.default)
            if (mail.is_multipart() or mail.get_content_type() != "text/plain"
                    or any(mail.get_all(header) for header in
                           ("Cc", "Bcc", "Resent-To", "In-Reply-To", "References"))
                    or any(len(mail.get_all(header, [])) != 1 for header in
                           ("From", "To", "Message-ID", "Subject"))
                    or len(getaddresses(mail.get_all("From", []))) != 1
                    or str(mail["Message-ID"]).strip() != message_id):
                return None
            row = _parse_email_message(int(uid), raw)
            row["subject"] = str(mail["Subject"])
            return row
        finally:
            try:
                client.logout()
            except Exception:
                pass

    def fetch(self, *, mailbox: str = "INBOX", limit: int = 20) -> list[dict[str, Any]]:
        """Return the newest ``limit`` messages as parsed rows (newest first)."""

        client = self._imap()
        try:
            client.select(_quote_mailbox(mailbox))
            status, data = client.uid("search", None, "ALL")
            if status != "OK":
                raise RuntimeError(f"IMAP search failed: {status}")
            uids = (data[0] or b"").split()[-limit:]
            rows = []
            for uid in reversed(uids):
                status, parts = client.uid("fetch", uid, "(RFC822)")
                if status != "OK" or not parts or parts[0] is None:
                    continue
                raw = next((item[1] for item in parts if isinstance(item, tuple)), None)
                if raw is None:
                    continue
                rows.append(_parse_email_message(int(uid), raw))
            return rows
        finally:
            client.logout()

    def search_uid_by_message_id(self, message_id: str, mailbox: str = "INBOX") -> int | None:
        """Resolve an RFC822 Message-ID to the IMAP UID that holds it."""

        client = self._imap()
        try:
            client.select(_quote_mailbox(mailbox))
            status, data = client.uid("search", None, f'(HEADER Message-ID "{message_id}")')
            if status != "OK":
                return None
            uids = (data[0] or b"").split()
            return int(uids[-1]) if uids else None
        finally:
            client.logout()

    def fetch_raw(self, *, uid: int, mailbox: str = "INBOX") -> dict[str, Any] | None:
        """Fetch and parse one message by IMAP UID."""

        client = self._imap()
        try:
            client.select(_quote_mailbox(mailbox))
            status, parts = client.uid("fetch", str(uid).encode(), "(RFC822)")
            if status != "OK":
                return None
            raw = next((item[1] for item in parts or [] if isinstance(item, tuple)), None)
            return None if raw is None else _parse_email_message(uid, raw)
        finally:
            client.logout()


def _peer(chat: ChatRef) -> str:
    return str(getattr(chat, "id", chat))


def _subject_for(text: str) -> str:
    first_line = text.strip().splitlines()[0] if text.strip() else ""
    return (first_line[:57] + "...") if len(first_line) > 60 else (first_line or "userio")


@dataclass(frozen=True, slots=True)
class EmailOperatorReceipt:
    """SMTP-accepted RFC822 identity, separate from an incoming integer IMAP UID."""

    id: str
    chat_id: str
    text: str
    out: bool = True


_CONFIGURED_PROJECTION = object()


def _native_email_read_message(row, first_attachment, evaluator) -> ChatMessage:
    """Project one decoded row after the existing transport read.

    Attachment bytes, account selection and transport objects never enter
    this local pure command. Retain the already parsed datetime on the SDK
    object rather than reconstructing it from display JSON.
    """
    from universal_userio.rust_core_binding import CoreBindingError, evaluate_result

    date = row.get("date")
    try:
        date_wire = date.isoformat() if date is not None else None
        attachment = (
            {"filename": first_attachment[0], "media_type": first_attachment[1]}
            if first_attachment is not None else None
        )
        payload = dict(
            uid=int(row["uid"]), sender=str(row["sender"]),
            body=str(row.get("body") or ""),
            message_id=str(row.get("message_id") or ""),
            reply_to_message_id=row.get("in_reply_to"),
            date=date_wire, attachment=attachment,
        )
    except (AttributeError, IndexError, KeyError, TypeError, ValueError, OverflowError):
        raise CoreBindingError() from None
    result = evaluate_result(evaluator, "adapter.email.read_message", payload)
    expected = dict(
        chat_id=payload["sender"], id=payload["uid"], text=payload["body"],
        sender_id=payload["sender"], date=date_wire,
        media_type=attachment["media_type"] if attachment else None,
        filename=attachment["filename"] if attachment else None,
        caption=None, buttons=[], out=False, reply_to_msg_id=None,
        provider_reply_to_message_id=payload["reply_to_message_id"],
    )
    if (type(result) is not dict or set(result) != set(expected) | {"provider_message_id"}
            or any(result[key] != value for key, value in expected.items())
            or type(result["id"]) is not int or result["out"] is not False
            or type(result["buttons"]) is not list
            or (result["provider_message_id"] is not None
                and type(result["provider_message_id"]) is not str)):
        raise CoreBindingError()
    return ChatMessage(**{**result, "date": date})


def _native_email_chat_summaries(rows, evaluator) -> list[ChatSummary]:
    """Project only sender display strings from the existing decoded page."""
    from universal_userio.rust_core_binding import CoreBindingError, evaluate_result

    senders = [str(row.get("sender") or "") for row in rows]
    result = evaluate_result(evaluator, "adapter.email.list_chats", {"senders": senders})
    expected_ids = set(senders) - {""}
    if type(result) is not list or len(result) != len(expected_ids):
        raise CoreBindingError()
    seen = set()
    for summary in result:
        if (type(summary) is not dict
                or set(summary) != {"id", "title", "username", "kind", "unread_count"}
                or type(summary["id"]) is not str or summary["id"] not in expected_ids
                or summary["id"] in seen or summary["title"] != summary["id"]
                or summary["username"] is not None or summary["kind"] != "dm"
                or type(summary["unread_count"]) is not int or summary["unread_count"] != 0):
            raise CoreBindingError()
        seen.add(summary["id"])
    return [ChatSummary(**summary) for summary in result]


# REMOVE_AFTER 2027-02-28: retire the Python direct email channel/account config path after
# registered Rust mail capabilities preserve stable operator IDs, native readback and media parity.
class EmailChannel:
    """Universal email channel over an injected SMTP/IMAP transport."""

    platform = "email"
    capabilities = frozenset({"read", "send", "media", "download"})

    def __init__(self, transport: SmtpImapTransport, *, projection_evaluator=_CONFIGURED_PROJECTION) -> None:
        self._transport = transport
        # Select lazily only for ordinary SDK reads. Send/download and the
        # existing transport construction remain untouched. Explicit None
        # retains the existing selected Python rollback mode.
        self._projection_evaluator = projection_evaluator

    @classmethod
    def from_env(cls, env: Mapping[str, str] | None = None) -> "EmailChannel":
        return cls(SmtpImapTransport(email_env_config(env)))

    @classmethod
    def from_himalaya(cls, alias: str | None = None, *, config_path: str | None = None) -> "EmailChannel":
        """Build the channel from a himalaya config.toml account.

        ``alias`` selects ``accounts.<alias>``; ``None`` picks the account
        marked ``default = true``. Passwords never sit in the config — they
        come from the account's ``password.command``, so secrets stay in the
        operator's secret store.
        """
        default_config = "/home/roomhacker/.config/himalaya/config.toml"
        path = _Path(config_path or os.environ.get("USERIO_HIMALAYA_CONFIG") or default_config)
        if not path.exists():
            path = _Path("~/.config/himalaya/config.toml").expanduser()
        config = tomllib.loads(path.read_text(encoding="utf-8"))
        accounts = config.get("accounts") or {}
        name = alias or next(
            (n for n, a in accounts.items() if a.get("default")), next(iter(accounts), None),
        )
        if not name or name not in accounts:
            raise ValueError(f"himalaya account {name!r} not found in {path}")
        account = accounts[name]

        def uri(key: str, fallback_host: str, fallback_port: int) -> tuple[str, int, bool]:
            value = str(account.get(key) or "")
            if not value:
                return fallback_host, fallback_port, False
            scheme, _, rest = value.partition("://")
            host, _, port = rest.partition(":")
            ssl = scheme.lower() in {"imaps", "smtps", "ssl"}
            return host, int(port or fallback_port), ssl

        def password(kind: str) -> str:
            command = (account.get(kind) or {}).get("sasl", {}).get("plain", {}).get("password", {}).get("command")
            if not command:
                raise ValueError(f"himalaya account {name!r} has no {kind} password.command")
            argv = shlex.split(command) if isinstance(command, str) else command
            if not isinstance(argv, (list, tuple)) or not argv or not all(
                isinstance(argument, str) and argument for argument in argv
            ):
                raise ValueError(f"himalaya account {name!r} has an invalid {kind} password.command")
            result = subprocess.run(
                list(argv), stdin=subprocess.DEVNULL, capture_output=True, text=True,
                timeout=30, check=False,
            )
            if result.returncode != 0:
                raise ValueError(f"{kind} password command failed: {result.stderr.strip()[:200]}")
            return result.stdout.strip()

        imap_host, imap_port, imap_ssl = uri("imap.server", "imap.gmail.com", 993)
        smtp_host, smtp_port, smtp_ssl = uri("smtp.server", "smtp.gmail.com", 465)
        user = str(account.get("smtp", {}).get("sasl", {}).get("plain", {}).get("username")
                   or account.get("imap", {}).get("sasl", {}).get("plain", {}).get("username") or "")
        if not user:
            raise ValueError(f"himalaya account {name!r} has no username")
        cfg = EmailEnvConfig(
            smtp_host=smtp_host, smtp_port=smtp_port, smtp_user=user,
            smtp_password=password("smtp"), imap_host=imap_host, imap_port=imap_port,
            imap_user=user, imap_password=password("imap"), sender=user,
        )
        if imap_ssl != cfg.imap_ssl or smtp_ssl != cfg.smtp_ssl:
            # the dataclass derives ssl from the port; keep the parsed values honest
            object.__setattr__(cfg, "imap_host", imap_host)
            object.__setattr__(cfg, "imap_port", imap_port)
        return cls(SmtpImapTransport(cfg))

    def _to_message(self, row: dict[str, Any]) -> ChatMessage:
        attachments = row.get("attachments") or []
        first = attachments[0] if attachments else None
        if self._projection_evaluator is _CONFIGURED_PROJECTION:
            from universal_userio.rust_core_binding import configured_read_evaluator
            self._projection_evaluator = configured_read_evaluator()
        if self._projection_evaluator is not None:
            return _native_email_read_message(row, first, self._projection_evaluator)
        # REMOVE_AFTER 2027-03-31: retain explicit Python read projection
        # rollback until the selected compiled adapter parity is accepted.
        return ChatMessage(
            chat_id=str(row["sender"]),
            id=int(row["uid"]),
            text=str(row.get("body") or ""),
            sender_id=str(row["sender"]),
            date=row.get("date"),
            provider_message_id=_single_message_id([str(row.get('message_id') or '')]),
            provider_reply_to_message_id=row.get('in_reply_to'),
            media_type=first[1] if first else None,
            filename=first[0] if first else None,
            out=False,
        )

    async def list_chats(self) -> list[ChatSummary]:
        rows = await asyncio.to_thread(self._transport.fetch, limit=100)
        if self._projection_evaluator is _CONFIGURED_PROJECTION:
            from universal_userio.rust_core_binding import configured_read_evaluator
            self._projection_evaluator = configured_read_evaluator()
        if self._projection_evaluator is not None:
            return _native_email_chat_summaries(rows, self._projection_evaluator)
        # REMOVE_AFTER 2027-03-31: retain explicit Python summary rollback
        # until the selected compiled adapter parity is accepted.
        chats: dict[str, ChatSummary] = {}
        for row in rows:
            sender = str(row.get("sender") or "")
            if sender and sender not in chats:
                chats[sender] = ChatSummary(
                    id=sender, title=sender, username=None, kind="dm", unread_count=0
                )
        return list(chats.values())

    async def read_chat(self, chat: ChatRef, limit: int | None = 100) -> list[ChatMessage]:
        peer = _peer(chat)
        rows = await asyncio.to_thread(self._transport.fetch, limit=max(limit or 100, 100))
        matching = [row for row in rows if str(row.get("sender") or "") == peer]
        return [self._to_message(row) for row in matching][: limit or 100]

    async def read_message(self, chat: ChatRef, message_id: int) -> ChatMessage | None:
        peer = _peer(chat)
        row = await asyncio.to_thread(self._transport.fetch_raw, uid=message_id)
        if row is None or str(row.get("sender") or "") != peer:
            return None
        return self._to_message(row)

    async def download_media(self, chat: ChatRef, message: MessageRef) -> DownloadedMedia:
        message_id = int(getattr(message, "id", message))
        row = await asyncio.to_thread(self._transport.fetch_raw, uid=message_id)
        if row is None:
            raise ValueError(f"email message {message_id} not found")
        attachments = row.get("attachments") or []
        if not attachments:
            raise ValueError(f"email message {message_id} has no attachments")
        wanted = getattr(message, "filename", None)
        chosen = next((a for a in attachments if a[0] == wanted), attachments[0])
        return DownloadedMedia(
            chat_id=_peer(chat),
            message_id=message_id,
            data=chosen[2],
            mime_type=chosen[1],
            filename=chosen[0],
        )

    async def download(self, chat: ChatRef, message: MessageRef) -> DownloadedMedia:
        """Canonical file-download alias for the attachment implementation."""

        return await self.download_media(chat, message)

    async def send_message(
        self, chat: ChatRef, text: str, *, reply_to: int | None = None
    ) -> ChatMessage:
        recipient = _peer(chat)
        in_reply_to: str | None = None
        if reply_to:
            parent = await asyncio.to_thread(self._transport.fetch_raw, uid=reply_to)
            in_reply_to = f"<{parent['uid']}@userio>" if parent else None
        await asyncio.to_thread(
            self._transport.send,
            recipient=recipient,
            body=text,
            subject=_subject_for(text),
            in_reply_to=in_reply_to,
        )
        # Outgoing emails get no IMAP UID here; 0 marks a locally originated copy.
        return ChatMessage(chat_id=recipient, id=0, text=text, sender_id=None, out=True)

    def operator_message_id(self, chat: ChatRef, idempotency_key: str) -> str:
        """Recover the exact operator wire identity before or after a lost ACK; not a replay grant."""
        if not isinstance(idempotency_key, str) or not 0 < len(idempotency_key) <= 512:
            raise ValueError("Email operator idempotency key is required")
        cfg = self._transport.config
        sender = parseaddr(cfg.sender)[1]
        recipient = _peer(chat)
        if (not sender or "@" not in sender or parseaddr(recipient)[1] != recipient
                or not re.fullmatch(r'[^\s@<>]+@[^\s@<>]+', recipient)):
            raise ValueError("Exact email operator sender and recipient are required")
        scope = [getattr(cfg, "smtp_host", ""), getattr(cfg, "smtp_user", ""),
                 sender, recipient, idempotency_key]
        digest = hashlib.sha256(json.dumps(scope, separators=(",", ":"), ensure_ascii=False).encode()).hexdigest()
        return f"<{digest}@userio.local>"

    async def send_operator_message(
        self, chat: ChatRef, text: str, *, idempotency_key: str,
    ) -> EmailOperatorReceipt:
        """Return the accepted SMTP identity; SMTP does not promise idempotent replay."""
        recipient = _peer(chat)
        identity = self.operator_message_id(chat, idempotency_key)
        receipt = await asyncio.to_thread(
            self._transport.send, recipient=recipient, body=text,
            subject=_subject_for(text), in_reply_to=None, message_id=identity,
        )
        if receipt != identity:
            raise ValueError("SMTP returned a different Message-ID; reconcile without replay")
        return EmailOperatorReceipt(id=receipt, chat_id=recipient, text=text)

    async def confirm_operator_receipt(
        self, chat: ChatRef, text: str, receipt_id: str,
    ) -> EmailOperatorReceipt:
        """Positive native Sent evidence of SMTP acceptance, never recipient delivery."""
        if not _valid_receipt_message_id(receipt_id):
            raise ValueError("Invalid email Message-ID")
        recipient = _peer(chat)
        read_sent = getattr(self._transport, "read_sent_by_message_id", None)
        if callable(read_sent):
            self_addressed = recipient == parseaddr(self._transport.config.sender)[1]
            row = await asyncio.to_thread(read_sent, receipt_id, allow_self_inbox=True) if self_addressed else await asyncio.to_thread(read_sent, receipt_id)
            if row is not None and row.get("subject") != _subject_for(text):
                row = None
        elif recipient.casefold() == parseaddr(self._transport.config.sender)[1].casefold():
            # Legacy injected/self-send transports may observe the actual self
            # copy. Production SMTP transport always uses native read-only Sent.
            uid = await asyncio.to_thread(self._transport.search_uid_by_message_id, receipt_id)
            row = await asyncio.to_thread(self._transport.fetch_raw, uid=uid) if uid is not None else None
        else:
            row = None
        expected_body = text.replace("\r\n", "\n").replace("\r", "\n")
        if not expected_body.endswith("\n"):
            expected_body += "\n"
        if (not row or row.get("message_id") != receipt_id
                or row.get("sender", "").casefold() != parseaddr(self._transport.config.sender)[1].casefold()
                or [value.casefold() for value in row.get("recipients", [])] != [recipient.casefold()]
                or row.get("body", "").replace("\r\n", "\n").replace("\r", "\n") != expected_body):
            raise ValueError("Email evidence does not match sender, recipient, text and Message-ID")
        return EmailOperatorReceipt(id=receipt_id, chat_id=recipient, text=text)

    async def acknowledge_chat(self, chat: ChatRef) -> None:
        raise AdapterNotSupported("email channel does not support acknowledge_chat")

    async def forward_message(
        self, source_chat: ChatRef, message: MessageRef, target_chat: ChatRef
    ) -> ChatMessage:
        raise AdapterNotSupported("email channel does not support forward_message")

    async def delete_message(self, chat: ChatRef, message: MessageRef) -> bool:
        raise AdapterNotSupported("email channel does not support delete_message")

    async def edit_message(self, chat: ChatRef, message: MessageRef, text: str) -> ChatMessage:
        raise AdapterNotSupported("email channel does not support edit_message")

    async def react(self, chat: ChatRef, message: MessageRef, emoji: str) -> None:
        raise AdapterNotSupported("email channel does not support react")

    def typing(self, chat: ChatRef):
        raise AdapterNotSupported("email channel does not support typing")
