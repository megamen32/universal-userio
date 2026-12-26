"""A local unanswered frame is not durable relay terminal reconciliation."""
import threading

import pytest
from universal_userio import noticeplace_calls, telegram_calls
from test_telegram_fenced_generation import (
    GEN, OWNER, PAYLOAD, setup, close, direct_args, fenced,
)


@pytest.mark.parametrize('relay_fields', [
    {},
    {'relay_status': ''},  # generic {} from the relay status endpoint
    {'relay_status': 'ACCEPTED'},
    {'relay_status': 'CLOSED', 'relay_reconciliation': 'confirmed'},  # unbound claims
    {'relay_reconciliation': 'pending'},
])
def test_admitted_unanswered_restart_without_exact_terminal_proof_is_unknown(
        setup, monkeypatch, relay_fields):
    service, root, calls, provider, worker, args, call_id = setup
    monkeypatch.setattr(threading.Thread, 'start', lambda thread:thread._target(*thread._args))
    admitted = calls.start(**direct_args(args))
    calls._save(dict(admitted, status='unanswered', answered=False, **relay_fields))
    # The local manager restarted before durable provider terminal proof.
    restarted = service._telegram_calls = telegram_calls.TelegramCalls(service, root)
    assert not restarted.active
    service.messenger_providers = {}
    result = fenced(service)
    assert result['call_id'] == call_id and result['store_generation'] == GEN
    assert result['request_id'] == args['request_id']
    assert result['safe_to_fallback'] is False
    assert result['status'] == 'unknown'
    assert result['answered'] is None and result['uncertain'] is True
    assert result['ended'] is False and result['ok'] is False
    decision = close(service)
    assert decision['call_id'] == call_id
    assert decision['outcome'] == 'call_exists'
    assert decision['safe_to_fallback'] is False
    worker.assert_called_once()
    provider._capabilities.assert_called_once()


def test_legacy_unanswered_semantics_are_unchanged(setup, monkeypatch):
    service, root, calls, provider, worker, args, call_id = setup
    monkeypatch.setattr(threading.Thread, 'start', lambda thread:thread._target(*thread._args))
    admitted = calls.start(**args)
    calls._save(dict(admitted, status='unanswered', answered=False))
    service._telegram_calls = telegram_calls.TelegramCalls(service, root)
    service.messenger_providers = {}
    result = noticeplace_calls.noticeplace_call(service, OWNER, PAYLOAD, channel='telegram')
    assert result['call_id'] == call_id
    assert result['status'] == 'unanswered' and result['ended'] is True
    assert result['safe_to_fallback'] is True and result['answered'] is False
    assert 'receipt_type' not in result
    worker.assert_called_once()
