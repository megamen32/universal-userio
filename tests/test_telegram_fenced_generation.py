"""Offline Telegram generation fence: real local ledger, no provider effects."""
from concurrent.futures import ThreadPoolExecutor
import json
from pathlib import Path
import threading
from types import SimpleNamespace
from unittest.mock import Mock
import uuid

import pytest
from universal_userio import matrix_calls, noticeplace_calls, telegram_calls


OWNER = 'fixture-owner'
DEST = dict(account_ref='telegram:100001', target='100002')
GEN = '0123456789abcdef0123456789abcdef'
OTHER = 'fedcba9876543210fedcba9876543210'
MARKER = '.noticeplace-telegram-generation'
PAYLOAD = dict(incident_id='synthetic-incident', title='Synthetic',
               delivery_key='synthetic-delivery', store_generation=GEN,
               expected_binding=dict(actor_id=OWNER,**DEST))


@pytest.fixture
def setup(tmp_path, monkeypatch):
    monkeypatch.setenv('USERIO_TELEGRAM_NOTICE_ACCOUNT', DEST['account_ref'])
    monkeypatch.setenv('USERIO_TELEGRAM_NOTICE_TARGET', DEST['target'])
    monkeypatch.setattr(matrix_calls, '_store_mount_is_rw', lambda _: True)
    store = Mock(default_user_id=OWNER)
    store.capability_enabled.return_value = True
    store.accounts.return_value = [{'id': DEST['account_ref'], 'provider': 'telegram', 'enabled': True}]
    provider = Mock(authorized_user=OWNER, account_ref=DEST['account_ref'], sender_id='100001')
    provider._request.side_effect = AssertionError('no external provider')
    service = SimpleNamespace(_store=store, messenger_providers={DEST['account_ref']:provider},
                              _manual_send_lock=threading.Lock())
    root = tmp_path/'telegram-calls'
    root.mkdir(mode=0o700)
    (root/MARKER).write_text(GEN+'\n')
    (root/MARKER).chmod(0o600)
    calls = service._telegram_calls = telegram_calls.TelegramCalls(service, root)
    worker = Mock()
    monkeypatch.setattr(telegram_calls.TelegramCalls, '_run', worker)
    request_id, purpose, greeting = noticeplace_calls._request(PAYLOAD)
    call_id = str(uuid.uuid5(uuid.NAMESPACE_URL, 'userio:telegram:'+OWNER+':'+request_id))
    args = dict(user_id=OWNER, **DEST, purpose=purpose, greeting=greeting,
                request_id=request_id, confirm=True)
    yield service, root, calls, provider, worker, args, call_id
    provider._request.assert_not_called()


def close(service, payload=PAYLOAD, owner=OWNER):
    return noticeplace_calls.noticeplace_close(service, owner, payload, channel='telegram')


def fenced(service, payload=PAYLOAD, owner=OWNER):
    return noticeplace_calls.noticeplace_fenced_call(service, owner, payload, channel='telegram')


def direct_args(args):
    return dict(args, _fence_generation=GEN,
                _scope_authority=telegram_calls._NOTICEPLACE_SCOPE_AUTHORITY)


def test_negative_receipt_is_permanent_and_late_original_cannot_admit(setup):
    service, root, calls, provider, worker, args, call_id = setup
    service.messenger_providers = {}
    first = close(service)
    assert first == dict(call_id=call_id, request_id=args['request_id'], channel='telegram',
                         **DEST, receipt_type='noticeplace-telegram-close-fenced-v1',
                         store_generation=GEN, outcome='closed_without_admission', safe_to_fallback=True)
    assert first == close(service)
    assert first == close(service, dict(PAYLOAD, title='Changed synthetic title'))
    # The new policy cannot resurrect this same request after restart.
    service.messenger_providers = {DEST['account_ref']:provider}
    restarted = service._telegram_calls = telegram_calls.TelegramCalls(service, root)
    with pytest.raises(ValueError, match='closed'):
        fenced(service)
    with pytest.raises(ValueError, match='closed|conflict'):
        restarted.start(**args)  # even a legacy admission shares the claim
    assert not (root/call_id/'call.json').exists()
    assert not restarted.active
    provider._capabilities.assert_not_called()
    worker.assert_not_called()


def test_partial_claim_cannot_be_closed_or_reused(setup):
    service, root, calls, provider, worker, args, call_id = setup
    (root/call_id).mkdir(mode=0o700)
    assert close(service)['outcome'] == 'unknown'
    assert not close(service)['safe_to_fallback']
    with pytest.raises(ValueError, match='conflict'):
        fenced(service)
    assert not (root/call_id/'call.json').exists()
    worker.assert_not_called()


def test_versioned_admitted_receipt_and_missing_relay_replay(setup, monkeypatch):
    service, root, calls, provider, worker, args, call_id = setup
    def answer(record, *_):
        calls._save(dict(record, status='active', answered=True))
    worker.side_effect = answer
    monkeypatch.setattr(threading.Thread, 'start', lambda thread:thread._target(*thread._args))
    first = fenced(service)
    assert first['receipt_type'] == 'noticeplace-telegram-admission-fenced-v1'
    assert first['store_generation'] == GEN and first['request_id'] == args['request_id']
    assert first['call_id'] == call_id and first['account_ref'] == DEST['account_ref']
    assert first['target'] == DEST['target'] and first['answered'] is True
    assert calls.get(call_id, OWNER)['store_generation'] == GEN
    service.messenger_providers = {}
    assert fenced(service) == first
    assert close(service)['outcome'] == 'call_exists'
    assert not close(service)['safe_to_fallback']
    provider._capabilities.assert_called_once()
    worker.assert_called_once()


def test_legacy_pin_does_not_produce_fenced_proof(setup, monkeypatch):
    service, root, calls, provider, worker, args, call_id = setup
    worker.side_effect = lambda record, *_: calls._save(dict(record, status='active', answered=True))
    monkeypatch.setattr(threading.Thread, 'start', lambda thread:thread._target(*thread._args))
    first = noticeplace_calls.noticeplace_call(service, OWNER, dict(PAYLOAD,expected_binding={'actor_id':'ignored-legacy-field'}), channel='telegram')
    assert first['answered'] and 'receipt_type' not in first
    assert 'store_generation' not in calls.get(call_id, OWNER)
    with pytest.raises(ValueError, match='generation|conflict'):
        fenced(service)
    assert not close(service)['safe_to_fallback']
    worker.assert_called_once()


@pytest.mark.parametrize('pin', [None, '', 'unknown', OTHER])
def test_wrong_generation_denied_before_any_claim_or_provider(setup, pin):
    service, root, calls, provider, worker, args, call_id = setup
    for fn in (fenced, close):
        with pytest.raises(PermissionError, match='generation|store'):
            fn(service, dict(PAYLOAD, store_generation=pin))
    assert not (root/call_id).exists()
    provider._capabilities.assert_not_called()
    worker.assert_not_called()


def test_wrong_owner_or_changed_binding_never_sees_closure(setup, monkeypatch):
    service, root, calls, provider, worker, args, call_id = setup
    assert close(service)['safe_to_fallback']
    for fn in (fenced, close):
        with pytest.raises(PermissionError):
            fn(service, owner='foreign-fixture')
    monkeypatch.setenv('USERIO_TELEGRAM_NOTICE_TARGET', '100003')
    for fn in (fenced, close):
        with pytest.raises(PermissionError, match='binding'):
            fn(service)
    monkeypatch.setenv('USERIO_TELEGRAM_NOTICE_TARGET', DEST['target'])
    monkeypatch.setenv('USERIO_TELEGRAM_NOTICE_ACCOUNT', 'telegram:100003')
    service._store.accounts.return_value.append(
        {'id':'telegram:100003','provider':'telegram','enabled':True})
    for fn in (fenced, close):
        with pytest.raises(PermissionError, match='binding'):
            fn(service)
    assert not (root/call_id/'call.json').exists()
    worker.assert_not_called()


def test_marker_replaced_after_preflight_cannot_admit(setup):
    service, root, calls, provider, worker, args, call_id = setup
    def replaced():
        replacement = root/'replacement'
        replacement.write_text(GEN+'\n')
        replacement.chmod(0o600)
        replacement.replace(root/MARKER)
    provider._capabilities.side_effect = replaced
    with pytest.raises(PermissionError, match='generation|store'):
        fenced(service)
    assert not (root/call_id).exists()
    worker.assert_not_called()


def test_cross_manager_close_wins_during_delayed_admission(setup):
    service, root, calls, provider, worker, args, call_id = setup
    before_claim, release = threading.Event(), threading.Event()
    def pause():
        before_claim.set()
        assert release.wait(5)
    provider._capabilities.side_effect = pause
    other = telegram_calls.TelegramCalls(service, root)
    with ThreadPoolExecutor(max_workers=1) as executor:
        admission = executor.submit(calls.start, **direct_args(args))
        try:
            assert before_claim.wait(3)
            assert not (root/call_id/'call.json').exists()
            service._telegram_calls = other
            service.messenger_providers = {}
            assert close(service)['safe_to_fallback']
        finally:
            release.set()
        with pytest.raises(ValueError, match='closed|conflict'):
            admission.result(5)
    assert not (root/call_id/'call.json').exists()
    worker.assert_not_called()


def test_separate_managers_cannot_both_dispatch_same_key(setup):
    service, root, calls, provider, worker, args, call_id = setup
    barrier = threading.Barrier(2)
    provider._capabilities.side_effect = lambda: barrier.wait(3)
    other = telegram_calls.TelegramCalls(service, root)
    with ThreadPoolExecutor(max_workers=2) as executor:
        futures = [executor.submit(manager.start, **direct_args(args)) for manager in (calls, other)]
        results = []
        for job in futures:
            try:
                results.append(job.result(5))
            except ValueError:
                pass
    assert len(results) == 1
    assert results[0]['call_id'] == call_id
    assert worker.call_count == 1
    assert not close(service)['safe_to_fallback']


def test_generic_start_cannot_forge_server_fence(setup):
    service, root, calls, provider, worker, args, call_id = setup
    with pytest.raises(PermissionError, match='server-controlled'):
        calls.start(**dict(args, _fence_generation=GEN, _scope_authority='fake'))
    assert not (root/call_id).exists()
    worker.assert_not_called()


def test_symlinked_marker_and_negative_receipt_never_prove_absence(setup, tmp_path):
    service, root, calls, provider, worker, args, call_id = setup
    marker = root/MARKER
    moved = tmp_path/'moved-marker'
    marker.rename(moved)
    marker.symlink_to(moved)
    with pytest.raises(PermissionError):
        close(service)
    marker.unlink()
    moved.rename(marker)
    assert close(service)['safe_to_fallback']
    receipt = root/call_id/'closed.json'
    moved = tmp_path/'moved-closure'
    receipt.rename(moved)
    receipt.symlink_to(moved)
    assert not close(service)['safe_to_fallback']
    worker.assert_not_called()


def test_former_owner_cannot_read_fenced_receipt_after_owner_changes(setup, monkeypatch):
    service, root, calls, provider, worker, args, call_id = setup
    worker.side_effect = lambda record, *_: calls._save(dict(record, status='active', answered=True))
    monkeypatch.setattr(threading.Thread, 'start', lambda thread:thread._target(*thread._args))
    assert fenced(service)['answered'] is True
    service._store.default_user_id = 'new-owned-fixture'
    with pytest.raises(PermissionError):
        fenced(service)


def test_prior_generation_closure_cannot_be_reused_after_marker_rotation(setup):
    service, root, calls, provider, worker, args, call_id = setup
    assert close(service)['safe_to_fallback']
    (root/MARKER).write_text(OTHER+'\n')
    for fn in (fenced, close):
        with pytest.raises(PermissionError):
            fn(service)
        with pytest.raises(ValueError, match='conflict'):
            fn(service, dict(PAYLOAD, store_generation=OTHER))
    assert not (root/call_id/'call.json').exists()
    worker.assert_not_called()


def test_http_telegram_fence_uses_existing_machine_token_and_exact_routes(tmp_path, monkeypatch):
    from http.server import ThreadingHTTPServer
    from urllib.error import HTTPError
    from urllib.request import Request, urlopen
    from universal_userio.http_api import handler
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    service = UserIOService(SQLiteUserIOStore(tmp_path/'db.sqlite3'), Mock(), Mock())
    monkeypatch.setenv('USERIO_MATRIX_NOTICE_TOKEN', 'synthetic-token')
    settle = Mock(return_value={'receipt_type':'noticeplace-telegram-close-fenced-v1',
                                'outcome':'closed_without_admission','safe_to_fallback':True})
    admission = Mock(return_value={'receipt_type':'noticeplace-telegram-admission-fenced-v1'})
    legacy = Mock(return_value={'answered':True})
    monkeypatch.setattr(noticeplace_calls, 'noticeplace_close', settle)
    monkeypatch.setattr(noticeplace_calls, 'noticeplace_fenced_call', admission)
    monkeypatch.setattr(noticeplace_calls, 'noticeplace_call', legacy)
    with ThreadingHTTPServer(('127.0.0.1', 0), handler(service, token='owner-test-token')) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        def request(token, path='fenced-v1/close'):
            suffix = '/'+path if path else ''
            req = Request(f'http://127.0.0.1:{server.server_port}/v1/calls/telegram/noticeplace{suffix}',
                          data=json.dumps(PAYLOAD).encode(), headers={'Authorization':'Bearer '+token,
                                                                    'Content-Type':'application/json'})
            try:
                with urlopen(req, timeout=2) as response:
                    return response.status, json.loads(response.read())
            except HTTPError as error:
                return error.code, json.loads(error.read())
        try:
            assert request('wrong')[0] == 401
            assert request('synthetic-token', 'close')[0] == 401
            settle.assert_not_called()
            assert request('synthetic-token', '') == (200, legacy.return_value)
            assert legacy.call_args.kwargs == {'channel':'telegram','machine_authorized':True}
            admission.assert_not_called()
            assert request('synthetic-token', 'fenced-v1') == (200, admission.return_value)
            assert admission.call_args.kwargs == {'channel':'telegram','machine_authorized':True}
            assert admission.call_args.args[-1] == PAYLOAD
            assert request('synthetic-token') == (200, settle.return_value)
            assert settle.call_args.kwargs == {'channel':'telegram','machine_authorized':True}
            assert request('owner-test-token')[0] == 200
            assert settle.call_args.kwargs == {'channel':'telegram','machine_authorized':False}
            service._store.set_user_capability('send', False)
            assert request('synthetic-token') == (403, {'error':'send_capability_disabled'})
            assert settle.call_count == 2
            assert request('synthetic-token', 'fenced-v1') == (403, {'error':'send_capability_disabled'})
            assert admission.call_count == 1
        finally:
            server.shutdown()
            thread.join(2)


def test_delayed_original_in_separate_process_is_fenced(setup, tmp_path):
    import os
    import subprocess
    import sys
    import time

    service, root, _, _, _, args, call_id = setup
    ready, released, dispatched = (tmp_path/name for name in ('ready','released','dispatched'))
    code = r'''
import json, sys, time
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock
from universal_userio import matrix_calls, telegram_calls

root, ready, released, dispatched = map(Path, sys.argv[1:5])
args = json.loads(sys.argv[5])
args['_scope_authority'] = telegram_calls._NOTICEPLACE_SCOPE_AUTHORITY
matrix_calls._store_mount_is_rw = lambda _: True
store = Mock(default_user_id=args['user_id'])
store.capability_enabled.return_value = True
store.accounts.return_value = [{'id':args['account_ref'],'provider':'telegram','enabled':True}]
provider = Mock(authorized_user=args['user_id'], account_ref=args['account_ref'],
                sender_id=args['account_ref'].split(':',1)[1])
provider._request.side_effect = AssertionError('no provider')
def preflight():
    ready.touch()
    deadline = time.monotonic()+4
    while not released.exists():
        assert time.monotonic() < deadline
        time.sleep(.01)
provider._capabilities.side_effect = preflight
service = SimpleNamespace(_store=store, messenger_providers={args['account_ref']:provider})
telegram_calls.TelegramCalls._run = lambda *a: dispatched.touch()
calls = telegram_calls.TelegramCalls(service, root)
try:
    calls.start(**args)
except ValueError as error:
    assert str(error) in {'call request closed','call request conflict'}
else:
    raise AssertionError('late original was admitted')
provider._request.assert_not_called()
'''
    env = dict(os.environ, PYTHONPATH=str(Path(telegram_calls.__file__).resolve().parents[1]),
               PYTHONDONTWRITEBYTECODE='1')
    with subprocess.Popen([sys.executable, '-c', code, str(root), str(ready), str(released),
                           str(dispatched), json.dumps(dict(args, _fence_generation=GEN))],
                          env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as child:
        try:
            deadline = time.monotonic()+4
            while not ready.exists():
                assert child.poll() is None and time.monotonic() < deadline
                time.sleep(.01)
            assert close(service)['safe_to_fallback']
        finally:
            released.touch()
            out, err = child.communicate(timeout=5)
        assert child.returncode == 0, (out, err)
    assert not dispatched.exists() and not (root/call_id/'call.json').exists()


def test_exact_relay_refusal_is_not_a_close_when_delayed_admission_wins(setup):
    service, root, calls, provider, worker, args, call_id = setup
    entered, release = threading.Event(), threading.Event()
    def pause():
        entered.set()
        assert release.wait(5)
    provider._capabilities.side_effect = pause
    other = telegram_calls.TelegramCalls(service, root)
    with ThreadPoolExecutor(max_workers=1) as executor:
        delayed = executor.submit(calls.start, **direct_args(args))
        try:
            assert entered.wait(3)
            service._telegram_calls = other
            service.messenger_providers = {}
            with pytest.raises(PermissionError, match='^existing account-bound Telegram relay required$'):
                fenced(service)
            assert not (root/call_id/'call.json').exists()
        finally:
            release.set()
        assert delayed.result(5)['call_id'] == call_id
    assert close(service)['outcome'] == 'call_exists'
    assert not close(service)['safe_to_fallback']
    assert worker.call_count == 1
