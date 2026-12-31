"""Configured WhatsApp draft path selects the same native transport once."""
import pytest
import universal_userio.rust_core_binding as binding
from universal_userio.adapters import WhatsAppChannelAdapter
from universal_userio.contracts import InboxMessage
from universal_userio.runtime import build_service
from universal_userio.whatsapp_connector import WhatsAppReplyConnector

ACCOUNT = "whatsapp:fixture"
PEER = "123456@s.whatsapp.net"
RECEIPT = "fixture-message-123"


def configured(tmp_path, monkeypatch, sender):
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    monkeypatch.setenv("USERIO_API_TOKEN", "synthetic-token")
    monkeypatch.setattr("universal_userio.runtime.FastAgentDraftGenerator", lambda **_: object())
    monkeypatch.setattr(binding, "native_whatsapp_text_sender_for", lambda _: sender, raising=False)
    service = build_service({
        "USERIO_DB_PATH": str(tmp_path / "fixture.sqlite3"),
        "USERIO_OWNER_SEED_FILE": str(tmp_path / "missing"),
        "USERIO_AI_ENDPOINT": "http://fixture.invalid",
        "USERIO_AI_TOKEN": "synthetic",
        "USERIO_AI_MODEL": "fixture",
        "USERIO_WHATSAPP_BRIDGE_URL": "http://fixture.invalid/bridge",
    })
    store = service._store
    owner = store.owner().user_id
    store.register_account(account_id=ACCOUNT, provider="whatsapp", display_name="fixture",
                           can_read=True, can_reply=True, credential_ref="fixture")
    chat, _ = service.receive(InboxMessage("whatsapp", "original", "fixture", "hello", 1,
                                           peer_id=PEER), route_id="whatsapp", account_ref=ACCOUNT)
    connector = WhatsAppReplyConnector(store, service, owner, ACCOUNT, "whatsapp", WhatsAppChannelAdapter)
    request = {
        "version": 1, "request_id": "draft:2", "operation": "reply", "account_ref": ACCOUNT,
        "input": {"kind": "draft", "conversation_id": chat, "peer_ref": PEER,
                  "text": "fictional draft", "reply_to": None, "attachments": []},
    }
    return service, owner, connector, request


def test_existing_admitted_reply_uses_exact_native_send_scope(tmp_path, monkeypatch):
    calls = []
    def send(*args):
        calls.append(args)
        return RECEIPT
    service, owner, connector, request = configured(tmp_path, monkeypatch, send)
    monkeypatch.setattr(service.whatsapp_outbox, "_request",
                        lambda *a: pytest.fail("Python transport called"))
    foreign = {**request, "account_ref": "whatsapp:foreign"}
    assert connector.execute(foreign)["error"]["code"] == "invalid_request"
    wrong_peer = {**request, "input": {**request["input"], "peer_ref": "foreign"}}
    assert connector.execute(wrong_peer)["error"]["code"] == "not_found"
    quoted = {**request, "input": {**request["input"], "reply_to": "other"}}
    assert connector.execute(quoted)["error"]["code"] == "unsupported_operation"
    assert not calls
    assert connector.execute(request)["result"] == {
        "status": "sent", "peer_ref": PEER, "message_ref": RECEIPT,
    }
    assert calls == [("http://fixture.invalid/bridge", "synthetic-token", 30.0,
                      PEER, owner, ACCOUNT, "draft:2", "fictional draft")]


@pytest.mark.parametrize("answer", [None, "", {"messageId": RECEIPT}, RuntimeError("opaque")])
def test_native_unknown_is_never_replayed_by_python(tmp_path, monkeypatch, answer):
    calls = []
    def send(*args):
        calls.append(args)
        if isinstance(answer, Exception):
            raise answer
        return answer
    service, _, connector, request = configured(tmp_path, monkeypatch, send)
    monkeypatch.setattr(service.whatsapp_outbox, "_request",
                        lambda *a: pytest.fail("Python replay"))
    assert connector.execute(request)["error"] == {"code": "unknown"}
    assert len(calls) == 1


def test_legacy_unscoped_api_and_explicit_python_mode_are_unmodified(tmp_path, monkeypatch):
    service, owner, connector, request = configured(tmp_path, monkeypatch, None)
    calls = []
    def legacy(method, path, payload):
        calls.append((method, path, payload))
        return {"messageId": RECEIPT}
    monkeypatch.setattr(service.whatsapp_outbox, "_request", legacy)
    assert connector.execute(request)["result"]["message_ref"] == RECEIPT
    assert calls == [("POST", "/send", {"chatId": PEER, "message": "fictional draft",
                                       "user_id": owner, "account_ref": ACCOUNT, "attempt_id": "draft:2"})]
    calls.clear()
    assert service.whatsapp_outbox.send(chat_id=PEER, text="plain", reply_to="quoted") == RECEIPT
    assert calls == [("POST", "/send", {"chatId": PEER, "message": "plain", "replyTo": "quoted"})]
