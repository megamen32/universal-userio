"""Configured QR replies retain exact source and native transport receipt."""
import pytest
from universal_userio import rust_core_binding as binding
from universal_userio.adapters import TelegramConnectorRefused
from universal_userio.runtime import telegram_outbox_from_env

ACCOUNT = "telegram:900000101"
PEER = "900000300"
SCOPE = dict(chat_id=PEER, account_ref=ACCOUNT, message_id="77", thread_id="70",
             expected_text="synthetic source", text="answer", request_id="draft_1")
RECEIPT = {"ok": True, "account_id": ACCOUNT, "peer_id": PEER,
           "message_id": "78", "reply_to_id": "77", "thread_id": "70",
           "text": "answer", "date": 123, "out": True}


def configured(monkeypatch, native):
    monkeypatch.setattr(binding, "native_telegram_source_reply_sender_for",
                        lambda selected: native, raising=False)
    outbox = telegram_outbox_from_env({"USERIO_TELEGRAM_QR_URL": "http://fixture.invalid",
                                       "USERIO_TELEGRAM_QR_TOKEN": "fixture-token"})
    outbox._probe = lambda *a: None
    return outbox


def test_exact_source_reply_uses_selected_native_once(monkeypatch):
    calls = []
    def native(*args):
        calls.append(args)
        return {"status": 200, "body": RECEIPT}
    outbox = configured(monkeypatch, native)
    outbox._runner = lambda *a, **k: pytest.fail("Legacy transport called")
    with pytest.raises(ValueError):
        outbox.reply_message(**{**SCOPE, "message_id": "99999999999"})
    assert not calls
    assert outbox.reply_message(**SCOPE) == RECEIPT
    assert calls == [("http://fixture.invalid", "fixture-token", 20,
                      ACCOUNT, PEER, "77", "70", "synthetic source", "answer", "draft_1", None)]


@pytest.mark.parametrize("body", [
    {"status": 200, "body": {**RECEIPT, "reply_to_id": "9"}},
    {"status": 200, "body": {**RECEIPT, "peer_id": "other"}},
    {"status": 200, "body": {}},
    {"status": 502, "body": {"code": "send_outcome_unknown", "submitted": "unknown"}},
    {"status": 409, "body": {"submitted": "unknown"}},
    RuntimeError("opaque"),
])
def test_native_unknown_or_conflict_never_replays(monkeypatch, body):
    calls = []
    def native(*args):
        calls.append(args)
        if isinstance(body, Exception):
            raise body
        return body
    outbox = configured(monkeypatch, native)
    outbox._runner = lambda *a, **k: pytest.fail("Legacy transport replay")
    with pytest.raises(RuntimeError) as error:
        outbox.reply_message(**SCOPE)
    assert not isinstance(error.value, TelegramConnectorRefused)
    assert len(calls) == 1


def test_refusal_and_duplicate_journal_keep_existing_binding(monkeypatch):
    duplicate = {"ok": True, "duplicate": True, "account_id": ACCOUNT, "peer_id": PEER,
                 "message_id": "78", "reply_to_id": "77", "thread_id": "70", "date": 123}
    answers = [{"status": 409, "body": {"code": "account_not_connected", "submitted": False}},
               {"status": 200, "body": duplicate}]
    calls = []
    def native(*args):
        calls.append(args)
        return answers.pop(0)
    outbox = configured(monkeypatch, native)
    outbox._runner = lambda *a, **k: pytest.fail("Legacy transport replay")
    with pytest.raises(TelegramConnectorRefused) as exc:
        outbox.reply_message(**SCOPE)
    assert exc.value.connector_code == "account_not_connected"
    assert outbox.reply_message(**SCOPE) == duplicate
    assert len(calls) == 2
