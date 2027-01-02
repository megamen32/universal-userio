"""Offline direct discard-receipt protocol. No provider or actual call.

The fake root verifies source behavior, not deployed root passthrough/activation.
"""
import asyncio
import json
import threading
from unittest.mock import AsyncMock, Mock
import uuid

import pytest
from universal_userio import call_audio, telegram_calls, telegram_terminal_receipt as terminal
from test_telegram_fenced_generation import setup, direct_args, fenced, close, GEN, DEST


@pytest.mark.parametrize('mode', [
    'exact_proposed_receipt', 'generic_true', 'foreign_call', 'wrong_admission',
    'wrong_rpc', 'malformed', 'timeout', 'eof', 'generic_close',
    'wrong_counter', 'wrong_account', 'wrong_recipient', 'wrong_type', 'false_discard',
    'generic_status', 'close_timeout', 'worker_error', 'accepted_request',
    'user_stop', 'tampered_counter', 'tampered_status', 'sync_failure',
    'native_exact', 'native_peer_refused', 'native_discard_refused', 'native_discard_malformed',
])
def test_only_exact_same_admission_terminal_proof_may_qualify_healthy_missed_call(
        setup, monkeypatch, mode):
    service, root, calls, original_provider, worker, args, call_id = setup
    monkeypatch.setattr(calls, '_emit', Mock())
    monkeypatch.setattr(call_audio, 'ARCHIVE', root/'empty-test-archive')
    with monkeypatch.context() as admission_fixture:
        admission_fixture.setattr(threading.Thread, 'start', lambda thread:thread._target(*thread._args))
        admitted = calls.start(**direct_args(args))
    request_id = admitted['request_id']
    # Proposed root relay receipt, not an assertion that the current relay supports it.
    exact = dict(receipt_type='telegram-relay-discard-fenced-v1', admission_id=call_id,
                 account_id=DEST['account_ref'], recipient_id=DEST['target'],
                 call_id='11', request_id='rpc-00000002', discarded=True)
    seen = []
    selected = []
    if mode.startswith('native_'):
        def evaluate(raw):
            request = json.loads(raw)
            operation = request['operation']
            selected.append(operation)
            input = request['input']
            if operation == 'telegram.validate_call_peer':
                assert input['caller'] == DEST['account_ref'].split(':')[1]
                assert input['target'] == DEST['target']
                assert input['receipt']['id'] == '11'
                value = {'valid': mode != 'native_peer_refused'}
            elif operation == 'telegram.validate_discard_receipt':
                assert input['expected'] == exact
                assert input['receipt'] == exact
                value = {'valid': mode != 'native_discard_refused'}
                if mode == 'native_discard_malformed':
                    value = {'valid': 1}
            elif operation == 'telegram.validate_terminal_missed':
                value = {'valid': True}
            else:
                raise AssertionError('unexpected core operation')
            return json.dumps(dict(version=1, request_id=request['request_id'], ok=True,
                                   result=value)).encode()
        monkeypatch.setattr(terminal, 'configured_read_evaluator', lambda: evaluate)
    stop = threading.Event()
    class FakeProvider:
        def _request(self, method, path, payload=None):
            seen.append((method,path,payload))
            if path.endswith('/start'):
                assert payload['admission_id'] == call_id
                return {}
            if '/updates?' in path:
                return {'events':[], 'next_cursor':0}
            if path.endswith('/rpc'):
                if payload['method'] == 'phone.requestCall':
                    assert payload['request_id'] == 'rpc-00000001'
                    result = {'id':'11','access_hash':'22','participant_id':DEST['target'],
                              'admin_id':DEST['account_ref'].split(':')[1],
                              'type':'phoneCallAccepted' if mode=='accepted_request' else 'phoneCallWaiting'}
                    # A receipt on the wrong originating RPC is not discard evidence.
                    return {'result':result, **({'terminal_receipt':exact} if mode=='wrong_rpc' else {})}
                assert payload['method'] == 'phone.discardCall'
                assert payload['request_id'] == 'rpc-00000002'
                assert payload['params']['peer'] == {'id':'11','access_hash':'22'}
                assert payload['params']['receipt_version'] == exact['receipt_type']
                assert payload['params']['receipt_request_id'] == exact['request_id']
                if mode == 'timeout':
                    raise TimeoutError('synthetic missing terminal ack')
                proof = dict(exact)
                if mode == 'foreign_call': proof['call_id'] = '12'
                if mode == 'wrong_admission': proof['admission_id'] = str(uuid.uuid4())
                if mode == 'wrong_counter': proof['request_id'] = 'rpc-00000003'
                if mode == 'wrong_account': proof['account_id'] = 'telegram:999'
                if mode == 'wrong_recipient': proof['recipient_id'] = '999'
                if mode == 'wrong_type': proof['receipt_type'] = 'unknown'
                if mode == 'false_discard': proof['discarded'] = False
                if mode == 'malformed': proof = {}
                if mode in ('generic_true','generic_close','wrong_rpc'):
                    return {'result':True}
                return {'result':proof}
            if path.endswith('/status'):
                return {} if mode=='generic_status' else {'state':'ACCEPTED','provider_attempted':True}
            if path.endswith('/close'):
                if mode=='close_timeout': raise TimeoutError('synthetic relay close lost')
                return {}  # never authoritative terminal evidence
            raise AssertionError('unexpected fake provider operation')

    async def scenario():
        reader = asyncio.StreamReader()
        def emit(event):
            reader.feed_data((json.dumps(event)+'\n').encode())
        class Writer:
            def write(self, line):
                frame = json.loads(line)
                if frame.get('action') == 'telegram_transport':
                    assert frame['call']['admission_id'] == call_id
                    emit({'event':'prepared','callId':'11111111-2222-4333-8444-555555555555'})
                    emit({'event':'telegram_rpc','request_id':'1','method':'phone.requestCall',
                          'params':{'user_id':DEST['target']}})
                elif frame.get('type') == 'rpc_result' and frame['request_id'] == '1':
                    if mode == 'native_peer_refused':
                        assert frame.get('error') is True
                        reader.feed_eof()
                        return
                    assert frame['result']['id'] == '11'
                    if mode == 'eof':
                        reader.feed_eof()
                    else:
                        emit({'event':'telegram_rpc','request_id':'2','method':'phone.discardCall',
                              'params':{'peer':{'id':'11','access_hash':'22'},'reason':'missed'}})
                elif frame.get('type') == 'rpc_result' and frame['request_id'] == '2':
                    # Current worker's actual terminal frame has no binding.
                    if mode=='worker_error': emit({'event':'error','reason':'synthetic_failure'})
                    emit({'event':'ended','reason':'unanswered'})
                    reader.feed_eof()
                    if mode=='user_stop': stop.set()
                elif frame.get('type') == 'hangup':
                    raise AssertionError('normal fake worker must not be called again')
            async def drain(self): pass
            def close(self): pass
            async def wait_closed(self): pass
        monkeypatch.setattr(telegram_calls.asyncio,'open_unix_connection',
                            AsyncMock(return_value=(reader,Writer())))
        await calls._call(admitted, FakeProvider(), stop)
        calls._save(admitted)
    asyncio.run(scenario())
    if mode=='tampered_counter':
        admitted['relay_terminal_missed']['request_id'] = 'rpc-00000003'
        calls._save(admitted)
    if mode=='tampered_status':
        admitted['relay_status'] = 'UNKNOWN'
        calls._save(admitted)
    if mode=='sync_failure':
        monkeypatch.setattr(telegram_calls, '_sync_claim', Mock(side_effect=OSError('synthetic fsync failure')))
    service._telegram_calls = telegram_calls.TelegramCalls(service, root)
    service.telegram_call_relays = {}
    result = fenced(service)
    assert result['call_id'] == call_id and result['request_id'] == request_id
    assert result['store_generation'] == GEN
    if mode in ('exact_proposed_receipt', 'native_exact'):
        # Desired future contract: root explicitly confirms a matching durable
        # provider Missed receipt, not a generic true/local-ended/EOF signal.
        assert result['safe_to_fallback'] is True
        assert result['answered'] is False and result['ended'] is True
        durable = service._telegram_calls.get(call_id, admitted['owner_user_id'])
        assert durable['relay_terminal_missed']['request_id'] == 'rpc-00000002'
        assert durable['relay_terminal_missed']['call_id'] == '11'
        assert durable['relay_terminal_missed']['store_generation'] == GEN
        assert 'access_hash' not in durable['relay_terminal_missed']
    else:
        assert result['safe_to_fallback'] is False
        assert result['answered'] is None and result['uncertain'] is True
    decision = close(service)
    assert decision['outcome'] == 'call_exists' and not decision['safe_to_fallback']
    assert len([p for m,path,p in seen if path.endswith('/rpc')
                and p['method']=='phone.requestCall']) == 1
    assert len([p for m,path,p in seen if path.endswith('/rpc')
                and p['method']=='phone.discardCall']) == (0 if mode in ('eof', 'native_peer_refused') else 1)
    original_provider._request.assert_not_called()

    if mode.startswith('native_'):
        assert selected[0] == 'telegram.validate_call_peer'
        if mode != 'native_peer_refused':
            assert selected[1] == 'telegram.validate_discard_receipt'
        if mode != 'native_exact':
            assert 'telegram.validate_terminal_missed' not in selected
