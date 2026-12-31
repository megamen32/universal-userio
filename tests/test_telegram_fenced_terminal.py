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

@pytest.mark.parametrize('core_result, expected', [
    ({'valid': True}, True),
    ({'valid': False}, False),
    ({'valid': 1}, False),
    ({'valid': True, 'unexpected': True}, False),
    (None, False),
])
def test_fenced_readback_uses_selected_terminal_proof_core(setup, monkeypatch, core_result, expected):
    import json
    from universal_userio import telegram_terminal_receipt as terminal
    service, root, calls, provider, worker, args, call_id = setup
    monkeypatch.setattr(threading.Thread, 'start', lambda thread:thread._target(*thread._args))
    admitted = calls.start(**direct_args(args))
    receipt = dict(receipt_type=terminal.DISCARD_RECEIPT, admission_id=call_id,
                   account_id=admitted['account_ref'], recipient_id=admitted['target'],
                   call_id='11', request_id='rpc-00000002', discarded=True,
                   owner_user_id=admitted['owner_user_id'],
                   noticeplace_request_id=admitted['request_id'], store_generation=GEN)
    calls._save(dict(admitted, status='unanswered', answered=False, relay_status='CLOSED',
                     provider_call_id='11', relay_discard_request_id='rpc-00000002',
                     relay_terminal_missed=receipt))
    seen = []
    def evaluate(raw):
        request = json.loads(raw)
        assert request['operation'] == 'telegram.validate_terminal_missed'
        assert request['input']['identity'] == call_id
        assert request['input']['record']['relay_terminal_missed'] == receipt
        assert 'purpose' not in request['input']['record']
        seen.append(request)
        if core_result is None:
            raise OSError('synthetic native failure')
        return json.dumps(dict(version=1, request_id=request['request_id'], ok=True,
                               result=core_result)).encode()
    monkeypatch.setattr(terminal, 'configured_read_evaluator', lambda: evaluate, raising=False)
    service._telegram_calls = telegram_calls.TelegramCalls(service, root)
    service.messenger_providers = {}
    result = fenced(service)
    assert seen
    assert result['safe_to_fallback'] is expected
    assert result['answered'] is (False if expected else None)
    if not expected:
        assert result['status'] == 'unknown'
    worker.assert_called_once()
    provider._request.assert_not_called()

def test_rejected_first_terminal_read_cannot_be_upgraded_before_sync(setup, monkeypatch):
    import json
    from universal_userio import telegram_terminal_receipt as terminal
    service, root, calls, provider, worker, args, call_id = setup
    monkeypatch.setattr(threading.Thread, 'start', lambda thread:thread._target(*thread._args))
    admitted = calls.start(**direct_args(args))
    receipt = dict(receipt_type=terminal.DISCARD_RECEIPT, admission_id=call_id,
                   account_id=admitted['account_ref'], recipient_id=admitted['target'],
                   call_id='11', request_id='rpc-00000002', discarded=True,
                   owner_user_id=admitted['owner_user_id'],
                   noticeplace_request_id=admitted['request_id'], store_generation=GEN)
    calls._save(dict(admitted, status='unanswered', answered=False, relay_status='CLOSED',
                     provider_call_id='11', relay_discard_request_id='rpc-00000002',
                     relay_terminal_missed=receipt))
    seen = []
    def evaluate(raw):
        request = json.loads(raw)
        seen.append(request)
        return json.dumps(dict(version=1, request_id=request['request_id'], ok=True,
                               result={'valid': len(seen) > 1})).encode()
    monkeypatch.setattr(terminal, 'configured_read_evaluator', lambda: evaluate, raising=False)
    service._telegram_calls = telegram_calls.TelegramCalls(service, root)
    service.messenger_providers = {}
    result = fenced(service)
    assert seen
    assert result['safe_to_fallback'] is False
    assert result['answered'] is None
    provider._request.assert_not_called()
