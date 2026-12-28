"""Fast, synthetic adapter tests for provider-owned group mutation counter-reads."""
from types import SimpleNamespace
import pytest
from universal_userio.messenger_telegram_mirror import TelegramMirrorProvider
from universal_userio.messenger_dion import DionMessengerProvider
from universal_userio import messenger_dion


def test_telegram_status_recovery_binds_account_action_peer_and_member():
    account="telegram:123"
    envelope={"action":"telegram_admin","channel":"telegram","user_id":"fixture","account_ref":account,
              "action_id":"action_"+"a"*64,"operation":"group_invite","peer_id":"-42",
              "payload":{"peer_id":"-42","participant_id":"99"}}
    base={"ok":True,"account_id":account,"operation":"group_invite","status":"complete",
          "peer_id":"-42","participant_id":"99","receipt":"telegram-admin:"+envelope["action_id"],
          "readback_verified":True}
    class Outbox:
        row=base
        calls=[]
        def telegram_admin_status(self,**kwargs):
            self.calls.append(kwargs)
            return self.row
        def telegram_admin_execute(self,**kwargs):
            pytest.fail("readback must never execute a provider mutation")
    outbox=Outbox()
    provider=TelegramMirrorProvider(SimpleNamespace(telegram_outbox=outbox),account,"fixture")
    assert provider.supports_mutation_readback(envelope)
    receipt=provider.readback_mutation(envelope)
    assert receipt["peer_id"]=="-42" and receipt["result"]["participant_id"]=="99"
    assert outbox.calls==[{"account_ref":account,"request_id":envelope["action_id"]}]
    for changes in ({"account_id":"telegram:124"},{"peer_id":"-43"},{"participant_id":"98"},
                    {"receipt":"wrong"},{"readback_verified":False},{"status":"unknown"}):
        outbox.row={**base,**changes}
        assert provider.readback_mutation(envelope) is None
    assert provider.readback_mutation({**envelope,"user_id":"other"}) is None


def test_telegram_status_optional_for_legacy_outbox():
    provider=TelegramMirrorProvider(SimpleNamespace(telegram_outbox=object()),"telegram:123","fixture")
    assert not provider.supports_mutation_readback({"action":"telegram_admin","operation":"group_create"})


def test_dion_recover_known_creation_ack_by_exact_get_without_repost(monkeypatch):
    account="dion:org:owner"
    envelope={"action":"dion_create","operation":"group_create","user_id":"fixture","account_ref":account,
              "payload":{"title":"Fixture"}}
    candidate={"account_ref":account,"operation":"group_create","peer_id":"room-exact","conversation_type":"GROUP",
               "title":"Fixture","readback_verified":False,"status":"partial","receipt":"dion:create:room-exact"}
    class Client:
        calls=[]
        row={"conversation_id":"room-exact","conversation_type":"GROUP","name":"Fixture"}
        def conversation(self,peer):
            self.calls.append(peer)
            return self.row
        def create_conversation(self,**kwargs):
            pytest.fail("status must not create another group")
    client=Client()
    monkeypatch.setattr(messenger_dion,"_client",lambda *a:(client,{}))
    provider=DionMessengerProvider(object(),account,"fixture")
    assert provider.supports_mutation_readback(envelope)
    assert provider.readback_mutation(envelope,None) is None  # lost assigned ID cannot be guessed
    assert client.calls==[]
    read=provider.readback_mutation(envelope,candidate)
    assert read["status"]=="complete" and read["readback_verified"] is True
    assert client.calls==["room-exact"]
    client.row={**client.row,"conversation_id":"another-room"}
    assert provider.readback_mutation(envelope,candidate) is None
    assert provider.readback_mutation(envelope,{**candidate,"receipt":"dion:create:another-room"}) is None
