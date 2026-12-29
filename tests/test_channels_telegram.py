"""Unit tests for the Telegram channel adapter (no network access)."""

import asyncio
from types import SimpleNamespace

import pytest
from telethon import types, errors

from userio_adapter_sdk import Contact, ChatOperationError

from universal_userio.channels.telegram import (
    TelegramAPI,
    _proxy_spec,
    parse_msg_url,
    telegram_env_config,
)


class _StubClient:
    """Minimal stand-in for a Telethon client instance."""


class _RichStubClient:
    def __init__(self) -> None:
        self.requests = []
        self.uploads = []
        self.kicks = []
        self.contact = types.User(id=42,first_name="Ada",last_name="Lovelace",username="ada",
                                  phone="15550001",contact=True)
        self.joined = False
        self.banned = False
        self.drop_after = set()
        self.drop_before = set()
        self.uncertain_reads = False

    async def get_entity(self, target):
        if target == "engineers":
            return SimpleNamespace(id=900, title="Engineers",megagroup=True)
        return self.contact or types.User(id=42,first_name="Ada",last_name="Lovelace",
                                          username="ada",phone="15550001",contact=False)

    async def send_file(self, target, file, **kwargs):
        self.uploads.append((target, file.read(), file.name, kwargs))
        return SimpleNamespace(
            id=81, message=kwargs.get("caption", ""), out=True,
            file=SimpleNamespace(name=file.name, mime_type=kwargs.get("mime_type")),
        )

    async def kick_participant(self, group, contact):
        self.kicks.append((group, contact))

    async def __call__(self, request):
        self.requests.append(request)
        name=request.__class__.__name__
        if name=="GetContactsRequest":
            if self.uncertain_reads:return SimpleNamespace()
            return SimpleNamespace(contacts=[SimpleNamespace(user_id=42)] if self.contact else [],
                                   users=[self.contact] if self.contact else [])
        if name=="GetParticipantRequest":
            if self.banned:
                row=type("ChannelParticipantBanned",(),{})()
                row.peer=SimpleNamespace(user_id=42);row.left=True
                row.banned_rights=SimpleNamespace(view_messages=True)
                return SimpleNamespace(participant=row)
            if self.joined:
                row=type("ChannelParticipant",(),{})();row.user_id=42
                return SimpleNamespace(participant=row)
            raise errors.UserNotParticipantError(request)
        if name in self.drop_before:
            self.drop_before.remove(name);raise TimeoutError("synthetic before-effect")
        result=SimpleNamespace()
        if name=="ImportContactsRequest":
            imported=request.contacts[0]
            self.contact=types.User(id=42,first_name=imported.first_name,last_name=imported.last_name,
                                    username="ada",phone=imported.phone,contact=True)
            result=SimpleNamespace(imported=[SimpleNamespace(client_id=imported.client_id,user_id=42)],
                                   users=[self.contact])
        elif name=="DeleteContactsRequest":self.contact=None
        elif name=="InviteToChannelRequest":self.joined=True
        elif name=="EditBannedRequest":
            self.banned=bool(request.banned_rights.view_messages)
            self.joined=False
        if name in self.drop_after:
            self.drop_after.remove(name);raise TimeoutError("synthetic lost ACK")
        return result


def test_parse_msg_url_public_and_private() -> None:
    assert parse_msg_url("https://t.me/somechannel/42") == ("somechannel", 42)
    assert parse_msg_url("https://t.me/c/123456/7") == (-100123456, 7)


def test_adapter_metadata() -> None:
    adapter = TelegramAPI(_StubClient())
    assert adapter.platform == "telegram"
    assert {
        "read", "send", "edit", "media", "download", "upload",
        "get_contact", "add_contact", "edit_contact", "remove_contact",
        "add_contact_to_group", "remove_contact_from_group",
    } <= adapter.capabilities


def test_telegram_profile_rejects_channel_peer() -> None:
    """A channel id/access hash must never be exposed as a user profile."""

    channel = types.ChannelForbidden(id=1566905024, access_hash=123, title="Global WB")

    assert TelegramAPI._profile_from_entity(channel) is None


def test_get_profile_does_not_request_user_details_for_channel() -> None:
    """Username resolution stops before users.getFullUser for a channel."""

    class Client:
        def __init__(self) -> None:
            self.requests = []

        async def get_entity(self, target):
            assert target == "globalwb"
            return types.ChannelForbidden(id=1566905024, access_hash=123, title="Global WB")

        async def __call__(self, request):
            self.requests.append(request)
            raise AssertionError("channel must not be passed to users.getFullUser")

    client = Client()
    profile = asyncio.run(TelegramAPI(client).get_profile("globalwb"))

    assert profile is None
    assert client.requests == []


@pytest.mark.parametrize("full_details_available", [True, False])
def test_get_profile_preserves_resolved_user_when_loading_full_details(full_details_available: bool) -> None:
    """Fast unit: detect dropped user profiles after full details; expected <1s, maximum 10s."""

    class Client:
        async def get_entity(self, target):
            assert target == "operator_test"
            return types.User(id=42, access_hash=123, first_name="Operator", username="operator_test")

        async def __call__(self, request):
            assert request.__class__.__name__ == "GetFullUserRequest"
            if not full_details_available:
                raise RuntimeError("optional profile details unavailable")
            return SimpleNamespace(full_user=SimpleNamespace(about="Public operator profile"))

    profile = asyncio.run(TelegramAPI(Client()).get_profile("operator_test"))

    assert profile is not None
    assert profile.user_id == 42
    assert profile.access_hash == 123
    assert profile.username == "operator_test"
    assert profile.first_name == "Operator"
    assert profile.about == ("Public operator profile" if full_details_available else None)


def test_file_contact_and_group_operations_are_provider_neutral() -> None:
    client = _RichStubClient()
    adapter = TelegramAPI(client)

    async def exercise():
        uploaded = await adapter.upload(
            "chat", b"hello", filename="hello.txt", mime_type="text/plain", caption="Hi"
        )
        found = await adapter.get_contact(42)
        added = await adapter.add_contact(Contact(display_name="Ada Byron", phone="+15550001"))
        edited = await adapter.edit_contact(42, display_name="Ada King")
        removed = await adapter.remove_contact(42)
        joined = await adapter.add_contact_to_group(42, "engineers")
        left = await adapter.remove_contact_from_group(42, "engineers")
        return uploaded, found, added, edited, removed, joined, left

    uploaded, found, added, edited, removed, joined, left = asyncio.run(exercise())
    assert (uploaded.filename, uploaded.text) == ("hello.txt", "Hi")
    assert client.uploads[0][1:3] == (b"hello", "hello.txt")
    assert found == Contact(
        id=42, display_name="Ada Lovelace", first_name="Ada", last_name="Lovelace",
        username="ada", phone="15550001", is_contact=True,
    )
    assert (added.display_name, edited.display_name) == ("Ada Byron", "Ada King")
    assert (removed, joined, left) == (True, True, True)
    reads={"GetContactsRequest","GetParticipantRequest"}
    writes=[item.__class__.__name__ for item in client.requests if item.__class__.__name__ not in reads]
    assert writes==["ImportContactsRequest","ImportContactsRequest","DeleteContactsRequest",
                    "InviteToChannelRequest","EditBannedRequest","EditBannedRequest"]
    assert sum(item.__class__.__name__ in reads for item in client.requests)>=10
    assert not client.kicks and not client.joined and not client.banned


def test_direct_contact_reconciles_lost_ack_and_same_phone_id():
    client=_RichStubClient()
    client.drop_after={"ImportContactsRequest","DeleteContactsRequest"}
    adapter=TelegramAPI(client)
    async def run():
        added=await adapter.add_contact(Contact(display_name="Fixture Contact",phone="+15550001"))
        assert added.id==42 and added.display_name=="Fixture Contact"
        assert await adapter.remove_contact(42)
    asyncio.run(run())
    names=[type(request).__name__ for request in client.requests]
    assert names.count("ImportContactsRequest")==1 and names.count("DeleteContactsRequest")==1
    assert not client.contact


def test_direct_invite_reapplies_only_after_exact_absence_and_kick_unbans_after_lost_ack():
    client=_RichStubClient()
    client.drop_before={"InviteToChannelRequest"}
    client.drop_after={"EditBannedRequest"}
    adapter=TelegramAPI(client)
    async def run():
        assert await adapter.add_contact_to_group(42,"engineers")
        assert client.joined
        assert await adapter.remove_contact_from_group(42,"engineers")
    asyncio.run(run())
    names=[type(request).__name__ for request in client.requests]
    assert names.count("InviteToChannelRequest")==2
    assert names.count("EditBannedRequest")==2
    assert not client.joined and not client.banned


def test_direct_kick_crash_between_ban_and_unban_has_bounded_expiry():
    from datetime import datetime, timezone
    class CrashClient(_RichStubClient):
        async def __call__(self,request):
            result=await super().__call__(request)
            if type(request).__name__=="EditBannedRequest" and request.banned_rights.view_messages:
                self.expiration=request.banned_rights.until_date
                raise SystemExit("synthetic process failure after confirmed provider ban")
            return result
    client=CrashClient();client.joined=True
    with pytest.raises(SystemExit):
        asyncio.run(TelegramAPI(client).remove_contact_from_group(42,"engineers"))
    assert not client.joined and client.banned
    seconds=(client.expiration-datetime.now(timezone.utc)).total_seconds()
    assert 30 < seconds <= 300


def test_direct_contact_unknown_counterread_does_not_repeat_import():
    client=_RichStubClient();client.uncertain_reads=True
    adapter=TelegramAPI(client)
    with pytest.raises(ChatOperationError,match="readback"):
        asyncio.run(adapter.add_contact(Contact(display_name="Fixture",phone="+15550001")))
    assert sum(type(request).__name__=="ImportContactsRequest" for request in client.requests)==1


def test_direct_self_join_lost_ack_and_unknown_precheck():
    class Client:
        joined=False
        uncertain=False
        writes=0
        async def get_entity(self,target):return SimpleNamespace(id=900)
        async def get_me(self):return SimpleNamespace(id=42)
        async def __call__(self,request):
            if type(request).__name__=="JoinChannelRequest":
                self.writes+=1;self.joined=True;raise TimeoutError("synthetic dropped ACK")
            if self.uncertain:raise TimeoutError("synthetic read outage")
            if not self.joined:raise errors.UserNotParticipantError(request)
            row=type("ChannelParticipantSelf",(),{})();row.user_id=42
            return SimpleNamespace(participant=row)
    client=Client(); adapter=TelegramAPI(client)
    assert asyncio.run(adapter.join_channel("https://t.me/fixture_team"))
    assert client.writes==1
    client=Client();client.uncertain=True
    assert not asyncio.run(TelegramAPI(client).join_channel("https://t.me/fixture_team"))
    assert client.writes==0


def test_env_config_resolution_and_fallbacks() -> None:
    config = telegram_env_config(
        {
            "TG_API_ID": "12345",
            "TG_API_HASH": "hash",
            "TG_SESSION": "session-string",
            "TG_PROXY": "socks5://127.0.0.1:1080",
        }
    )
    assert config.api_id == 12345
    assert config.proxy == {
        "proxy_type": "socks5",
        "addr": "127.0.0.1",
        "port": 1080,
        "rdns": True,
    }

    preferred = telegram_env_config(
        {
            "USERIO_TELEGRAM_API_ID": "9",
            "USERIO_TELEGRAM_API_HASH": "h",
            "USERIO_TELEGRAM_SESSION": "s",
        }
    )
    assert preferred.api_id == 9
    assert preferred.proxy is None


def test_env_config_missing_raises() -> None:
    with pytest.raises(ValueError, match="api_hash"):
        telegram_env_config({"TG_API_ID": "1", "TG_SESSION": "s"})


def test_proxy_spec_variants() -> None:
    assert _proxy_spec(None) is None
    assert _proxy_spec("http://proxy.local") is None
    authenticated = _proxy_spec("socks5h://user:pass@proxy.local:9050")
    assert authenticated == {
        "proxy_type": "socks5",
        "addr": "proxy.local",
        "port": 9050,
        "rdns": True,
        "username": "user",
        "password": "pass",
    }
