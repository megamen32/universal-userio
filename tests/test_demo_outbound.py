from __future__ import annotations

from dataclasses import dataclass
from io import BytesIO
import json
import os
from pathlib import Path

import pytest

from universal_userio.demo_outbound import DemoOutbound, DEMO_BOT_ACCOUNT
from universal_userio.service import DeliveryUnavailableError, UserIOService
from universal_userio.contracts import ReplyDraft
from universal_userio.store import SQLiteUserIOStore

UID = "demo-user-test"
EMAIL_ACCOUNT = "email:demo-a"
EMAIL_A = "userio-demo-alina@bezrabotnyi.com"
EMAIL_B = "userio-demo-boris@bezrabotnyi.com"


@dataclass
class Draft:
    id: str = "draft-test"
    body: str = "Тестовый ответ"


class Store:
    def accounts(self, *, user_id):
        assert user_id == UID
        return [
            {"id": EMAIL_ACCOUNT, "provider": "email", "enabled": True,
             "display_name": EMAIL_A, "credential_ref": "connector:test",
             "capabilities": ("read", "reply")},
            {"id": DEMO_BOT_ACCOUNT, "provider": "telegram", "enabled": True,
             "display_name": "Airlock Demo UserIO",
             "credential_ref": "telegram-bot-api:9105135197",
             "capabilities": ("read", "reply")},
        ]


class Vault:
    def load(self, ref, *, user_id, provider):
        assert (ref, user_id, provider) == ("connector:test", UID, "email")
        return {"account_id": EMAIL_ACCOUNT, "host": "mail.bezrabotnyi.com",
                "username": EMAIL_A, "password": "fixture-not-real"}


class SMTP:
    instances = []
    def __init__(self, host, port, timeout):
        assert (host, port) == ("mail.bezrabotnyi.com", 587)
        self.sent = []
        self.instances.append(self)
    def __enter__(self):return self
    def __exit__(self,*args):return False
    def ehlo(self):pass
    def has_extn(self, extension):return extension == "starttls"
    def starttls(self, *, context):pass
    def login(self, username, password):
        assert (username, password) == (EMAIL_A, "fixture-not-real")
    def send_message(self, message, *, from_addr, to_addrs):
        assert from_addr == EMAIL_A and to_addrs == [EMAIL_B]
        assert message["To"] == EMAIL_B
        assert "Тестовый ответ" in message.get_content()
        self.sent.append(message)
        return {}


def email_conv(sender=EMAIL_B):
    return {"source": EMAIL_ACCOUNT, "route_id": "email-read-only",
            "account_ref": EMAIL_ACCOUNT, "sender": sender, "peer_id": "",
            "conversation_kind": "direct"}


def telegram_conv(peer="540308572"):
    return {"source": "telegram", "route_id": "telegram",
            "account_ref": DEMO_BOT_ACCOUNT, "sender": "Никита",
            "peer_id": peer, "conversation_kind": "direct"}


def outbound(tmp_path, **kwargs):
    return DemoOutbound(user_id=UID, limiter_file=str(tmp_path/"limiter.json"),
                        clock=lambda: 2000000., vault=Vault(), **kwargs)


def test_other_user_never_uses_demo_transport(tmp_path):
    sender = outbound(tmp_path, smtp_factory=SMTP)
    assert sender.prepare(email_conv(), Draft(), user_id="personal-owner", store=Store()) is None


@pytest.mark.parametrize('scheduled,media', [(True, False), (False, True), (False, False)])
def test_demo_claim_never_downgrades_to_immediate_text(tmp_path, scheduled, media):
    class Claims(Store, SQLiteUserIOStore):
        def conversation(self, *args, **kwargs): return email_conv()
        def route_allowed(self, **kwargs): return True
        def draft_delivery_state(self, *args, **kwargs): return {'schedule_date': 123 if scheduled else None}
        def draft_attachment_snapshot(self, *args, **kwargs): return ['photo'] if media else []

    service = UserIOService(Claims(tmp_path / 'claims.sqlite'), None, None, demo_outbox=outbound(tmp_path, smtp_factory=SMTP))
    draft = ReplyDraft('claim', 'demo', 'Тестовый ответ', 'sending')
    if scheduled or media:
        with pytest.raises(DeliveryUnavailableError):
            service._prepare_claimed_draft(draft, user_id=UID)
    else:
        assert service._prepare_claimed_draft(draft, user_id=UID)().startswith('smtp:')


def test_mail_sends_only_between_first_party_demo_accounts(tmp_path):
    sender = outbound(tmp_path, smtp_factory=SMTP)
    send = sender.prepare(email_conv(), Draft(), user_id=UID, store=Store())
    assert send().startswith("smtp:")
    assert len(SMTP.instances[-1].sent) == 1


@pytest.mark.parametrize("target", [
    "external@example.net", "userio-demo-alina@bezrabotnyi.com",
    "bad@example.org\r\nBcc: victim@example.org"])
def test_mail_rejects_wrong_recipient(tmp_path,target):
    sender=outbound(tmp_path,smtp_factory=SMTP)
    with pytest.raises(DeliveryUnavailableError):
        sender.prepare(email_conv(target), Draft(), user_id=UID, store=Store())


def test_mail_is_not_replayed_under_fast_repeated_send(tmp_path):
    sender=outbound(tmp_path,smtp_factory=SMTP)
    sender.prepare(email_conv(),Draft("one"),user_id=UID,store=Store())()
    with pytest.raises(DeliveryUnavailableError,match="ограничена"):
        sender.prepare(email_conv(),Draft("two"),user_id=UID,store=Store())()


class FakeHTTP:
    def __init__(self, result):self.result=result
    def __enter__(self):return self
    def __exit__(self,*args):return False
    def read(self,n):return json.dumps(self.result).encode()


def test_telegram_bot_send_is_pinned(tmp_path):
    token=tmp_path/"bot.token"
    token.write_text("9105135197:"+"x"*35)
    os.chmod(token,0o600)
    calls=[]
    def open_url(req,timeout):
        calls.append((req.full_url,req.data,timeout))
        assert json.loads(req.data)["chat_id"] == 540308572
        return FakeHTTP({"ok":True,"result":{"chat":{"id":540308572},"message_id":42}})
    sender=outbound(tmp_path,bot_token_file=str(token),http_open=open_url)
    assert sender.prepare(telegram_conv(),Draft(),user_id=UID,store=Store())() == "telegram-bot:42"
    assert len(calls) == 1


def test_telegram_rejects_unlisted_peer_before_network(tmp_path):
    sender=outbound(tmp_path,bot_token_file="/not/used")
    with pytest.raises(DeliveryUnavailableError):
        sender.prepare(telegram_conv("123"),Draft(),user_id=UID,store=Store())


def test_telegram_rejects_malformed_response_without_leaking_token(tmp_path):
    token=tmp_path/"bot.token"
    token.write_text("9105135197:"+"x"*35)
    os.chmod(token,0o600)
    def open_url(req, timeout):
        return FakeHTTP({"ok":False,"description":"bad"})
    sender=outbound(tmp_path,bot_token_file=str(token),http_open=open_url)
    with pytest.raises(RuntimeError,match="no matching receipt"):
        sender.prepare(telegram_conv(),Draft(),user_id=UID,store=Store())()
