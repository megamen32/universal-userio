"""Bounded outbound delivery for one isolated Airlock demo user.

All user IDs, account IDs, recipients and transports are operator-pinned.
Production/personal UserIO conversations never pass through this adapter.
"""
from __future__ import annotations

import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import smtplib
import ssl
import time
from email.message import EmailMessage
from urllib import request

from .account_connections import ConnectorSecrets
from .service import DeliveryUnavailableError

DEMO_EMAILS = frozenset({
    "userio-demo-komanda@bezrabotnyi.com",
    "userio-demo-alina@bezrabotnyi.com",
    "userio-demo-boris@bezrabotnyi.com",
})
DEMO_BOT_ACCOUNT = "telegram:9105135197"
DEMO_BOT_PEERS = frozenset({"540308572", "8810909089"})
DEMO_SMTP_HOST = "mail.bezrabotnyi.com"


class DemoOutbound:
    """Prepare only explicitly approved demo drafts; never route personal traffic."""

    def __init__(self, *, user_id: str, bot_token_file: str = "",
                 limiter_file: str = "/var/lib/universal-userio/demo-outbound-limit.json",
                 smtp_factory=None, http_open=None, vault=None, clock=None):
        if not user_id:
            raise ValueError("demo user id is required")
        self.user_id = user_id
        self.bot_token_file = bot_token_file
        self.limiter_file = Path(limiter_file)
        self.smtp_factory = smtp_factory or smtplib.SMTP
        self.http_open = http_open or request.urlopen
        self.vault = vault or ConnectorSecrets()
        self.clock = clock or time.time

    def _limit(self) -> None:
        """Shared rate limit across all visitors; persists across backend restarts."""
        path = self.limiter_file
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        handle = os.open(path, os.O_CREAT | os.O_RDWR, 0o600)
        try:
            with os.fdopen(handle, "r+", encoding="utf-8") as file:
                fcntl.flock(file.fileno(), fcntl.LOCK_EX)
                raw = file.read(32768)
                try:
                    old = json.loads(raw) if raw else []
                except json.JSONDecodeError:
                    old = []
                now = self.clock()
                times = [float(t) for t in old if isinstance(t, (int, float))
                         and now - 3600 <= float(t) <= now]
                # Each public demo shares the same isolated account.
                if len(times) >= 12 or (times and now - times[-1] < 3):
                    raise DeliveryUnavailableError(
                        "Демо-отправка временно ограничена. Повторите позже.",
                        code="demo_send_rate_limited")
                times.append(now)
                file.seek(0)
                file.truncate()
                json.dump(times, file)
                file.flush()
                os.fsync(file.fileno())
        finally:
            # fdopen owns and closes the handle unless the open itself failed.
            pass

    @staticmethod
    def _check_message(body: str) -> str:
        if not isinstance(body, str) or not body.strip() or len(body.encode("utf-8")) > 5000:
            raise DeliveryUnavailableError(
                "Учебное сообщение должно содержать от 1 до 5000 байт",
                code="demo_invalid_message")
        return body

    def prepare(self, conversation: dict, draft, *, user_id: str, store):
        """Return sender callback for this demo only; None for all other users."""
        if user_id != self.user_id:
            return None
        source = str(conversation.get("source") or "")
        route = str(conversation.get("route_id") or "")
        account_ref = str(conversation.get("account_ref") or "")
        account = next((a for a in store.accounts(user_id=user_id)
                        if str(a.get("id")) == account_ref), None)
        if not account or not account.get("enabled") or "reply" not in account.get("capabilities", ()):
            raise DeliveryUnavailableError("Демонстрационный аккаунт не разрешает отправку")
        body = self._check_message(draft.body)

        if source.startswith("email:"):
            if source != account_ref or route != "email-read-only" or account.get("provider") != "email":
                raise DeliveryUnavailableError("Некорректный источник учебного письма")
            sender = str(account.get("display_name") or "").strip().lower()
            recipient = str(conversation.get("sender") or "").strip().lower()
            if sender not in DEMO_EMAILS or recipient not in DEMO_EMAILS or sender == recipient:
                raise DeliveryUnavailableError("Отправка возможна только между учебными ящиками")
            ref = str(account.get("credential_ref") or "")
            if not ref.startswith("connector:"):
                raise DeliveryUnavailableError("У учебного ящика нет защищённого SMTP-подключения")
            return lambda: self._send_email(ref, account_ref, sender, recipient, body, draft.id)

        if source == "telegram":
            peer = str(conversation.get("peer_id") or "")
            if (route != "telegram" or account_ref != DEMO_BOT_ACCOUNT
                    or str(account.get("credential_ref") or "") != "telegram-bot-api:9105135197"
                    or peer not in DEMO_BOT_PEERS
                    or str(conversation.get("conversation_kind") or "") != "direct"):
                raise DeliveryUnavailableError("Этот Telegram-диалог не входит в учебную группу")
            if not self.bot_token_file:
                raise DeliveryUnavailableError("Демо-бот не подключён для отправки")
            return lambda: self._send_telegram(peer, body, draft.id)

        raise DeliveryUnavailableError("Этот канал не поддерживается учебной отправкой")

    def _send_email(self, ref, account_ref, sender, recipient, body, draft_id):
        credentials = self.vault.load(ref, user_id=self.user_id, provider="email")
        if (credentials.get("account_id") != account_ref
                or credentials.get("host") != DEMO_SMTP_HOST
                or credentials.get("username", "").strip().lower() != sender):
            raise DeliveryUnavailableError("Демо SMTP не соответствует подключённому ящику")
        self._limit()
        message = EmailMessage()
        message["From"] = sender
        message["To"] = recipient
        message["Subject"] = "[Демо UserIO] Ответ"
        stamp = hashlib.sha256(draft_id.encode()).hexdigest()[:32]
        message["Message-ID"] = f"<demo-{stamp}@bezrabotnyi.com>"
        message.set_content(body)
        # Never use untrusted host/port from a web request.
        with self.smtp_factory(DEMO_SMTP_HOST, 587, timeout=12) as smtp:
            smtp.ehlo()
            if not smtp.has_extn("starttls"):
                raise DeliveryUnavailableError("SMTP требует STARTTLS")
            smtp.starttls(context=ssl.create_default_context())
            smtp.ehlo()
            smtp.login(sender, credentials["password"])
            refused = smtp.send_message(message, from_addr=sender, to_addrs=[recipient])
            if refused:
                raise RuntimeError("SMTP не принял учебного получателя")
        return "smtp:" + stamp

    def _send_telegram(self, peer, body, draft_id):
        p = Path(self.bot_token_file)
        if not p.is_file() or p.is_symlink() or (p.stat().st_mode & 0o077):
            raise DeliveryUnavailableError("Защищённый ключ демо-бота недоступен")
        token = p.read_text(encoding="utf-8").strip()
        if not re.fullmatch(r"9105135197:[A-Za-z0-9_-]{20,}", token):
            raise DeliveryUnavailableError("Неверный ключ демо-бота")
        self._limit()
        payload = json.dumps({"chat_id": int(peer), "text": body}).encode("utf-8")
        url = "https://api.telegram.org/bot" + token + "/sendMessage"
        req = request.Request(url, data=payload, headers={"Content-Type": "application/json"})
        try:
            with self.http_open(req, timeout=12) as response:
                result = json.loads(response.read(32768))
        except Exception:
            # Do not return a URL containing the bot secret; failure after a
            # network attempt is uncertain and the caller keeps the draft claimed.
            raise RuntimeError("Telegram demo transport did not confirm delivery") from None
        message = result.get("result") if isinstance(result, dict) else None
        if (not isinstance(message, dict) or result.get("ok") is not True
                or not isinstance(message.get("chat"), dict) or str(message["chat"].get("id")) != peer
                or type(message.get("message_id")) is not int or message["message_id"] <= 0):
            raise RuntimeError("Telegram demo transport returned no matching receipt")
        return "telegram-bot:" + str(message["message_id"])
