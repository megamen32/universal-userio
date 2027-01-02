"""Configured authoritative QR reconciliation uses one fixed native effect."""
import pytest

from universal_userio import rust_core_binding as binding
from universal_userio.adapters import TelegramQrHttpError
from universal_userio.runtime import telegram_outbox_from_env

ACCOUNT = "telegram:1"
PEER = "-123"
PAGE = {"account_id": ACCOUNT, "peer_id": PEER,
        "message_ids": [77], "provider_read_acknowledged": False,
        "message_evidence": [{"message_id": 77, "body_sha256": "fixture"}]}


def configured(monkeypatch, native):
    monkeypatch.setattr(binding, "native_telegram_reconcile_for", lambda _: native, raising=False)
    outbox = telegram_outbox_from_env({"USERIO_TELEGRAM_QR_URL": "http://fixture.invalid",
                                       "USERIO_TELEGRAM_QR_TOKEN": "fixture-token"})
    outbox._runner = lambda *a, **k: pytest.fail("Legacy QR transport called")
    return outbox


def test_actual_configured_reconcile_effect_preserves_scope(monkeypatch):
    calls = []
    def native(*args):
        calls.append(args)
        return {"status": 200, "body": PAGE, "retry_after": None}
    outbox = configured(monkeypatch, native)
    with pytest.raises(ValueError):
        outbox.reconcile_history(account_ref=ACCOUNT, peer_id=PEER, before_id=2147483648)
    with pytest.raises(ValueError):
        outbox.reconcile_history(account_ref=ACCOUNT, peer_id="foreign")
    assert not calls
    assert outbox.reconcile_history(account_ref=ACCOUNT, peer_id=PEER,
                                    limit=999, before_id=78) == PAGE
    assert calls == [("http://fixture.invalid", "fixture-token", ACCOUNT, PEER, 200, 78)]


@pytest.mark.parametrize("response", [
    {"status": 200, "body": {**PAGE, "peer_id": "foreign"}, "retry_after": None},
    {"status": 200, "body": {}, "retry_after": None},
    {"status": 200, "body": None, "retry_after": None},
    RuntimeError("opaque upstream"),
])
def test_native_failure_or_foreign_mirror_never_falls_back(monkeypatch, response):
    calls = []
    def native(*args):
        calls.append(args)
        if isinstance(response, Exception):
            raise response
        return response
    outbox = configured(monkeypatch, native)
    with pytest.raises(RuntimeError):
        outbox.reconcile_history(account_ref=ACCOUNT, peer_id=PEER)
    assert len(calls) == 1


def test_exact_native_429_rate_limit_remains_sanitized(monkeypatch):
    calls = []
    def native(*args):
        calls.append(args)
        return {"status": 429, "body": None, "retry_after": "123"}
    outbox = configured(monkeypatch, native)
    with pytest.raises(TelegramQrHttpError) as error:
        outbox.reconcile_history(account_ref=ACCOUNT, peer_id=PEER)
    assert error.value.code == 429
    assert error.value.retry_after_seconds == 123
    assert len(calls) == 1
