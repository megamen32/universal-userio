"""Offline admission/closure races: no provider, device or real call."""
from concurrent.futures import ThreadPoolExecutor
import json
import threading
import uuid
from unittest.mock import Mock

import pytest
from universal_userio import matrix_calls, noticeplace_calls


DEST = {'account_ref': 'matrix:test-a', 'room_id': '!test:invalid', 'target': '@b:invalid'}
PAYLOAD = {'incident_id': 'synthetic-incident', 'title': 'Synthetic',
           'delivery_key': 'synthetic-delivery',
           'expected_binding':dict(actor_id='owner',**DEST)}
GEN = '0123456789abcdef0123456789abcdef'
MARKER = '.noticeplace-matrix-generation'
FENCED_PAYLOAD = dict(PAYLOAD, store_generation=GEN)


@pytest.fixture
def setup(tmp_path, monkeypatch):
    for key, value in DEST.items():
        monkeypatch.setenv('USERIO_MATRIX_NOTICE_' + {
            'account_ref': 'ACCOUNT', 'room_id': 'ROOM', 'target': 'TARGET'}[key], value)
    monkeypatch.setattr(matrix_calls, 'CONTROL_CONFIG', tmp_path/'missing-control')
    service = Mock()
    service._store.default_user_id = 'owner'
    service._store.capability_enabled.return_value = True
    service._store.accounts.return_value = [
        {'id': DEST['account_ref'], 'provider': 'matrix', 'enabled': True,
         'display_name': '@a:invalid', 'credential_ref': 'connector:synthetic'}]
    service._store.ai_settings.return_value = None
    monkeypatch.setattr(matrix_calls.ConnectorSecrets, 'load', lambda *a, **k:
        {'homeserver': 'https://invalid', 'access_token': 'synthetic', 'matrix_user_id': '@a:invalid'})
    monkeypatch.setattr(matrix_calls, 'request_json', lambda *a, **k: {'user_id': '@a:invalid'})
    worker = Mock()
    monkeypatch.setattr(matrix_calls.MatrixCalls, '_run', worker)
    root = tmp_path/'calls'
    root.mkdir(mode=0o700)
    marker = root/MARKER
    marker.write_text(GEN+'\n')
    marker.chmod(0o600)
    monkeypatch.setattr(matrix_calls, '_store_mount_is_rw', lambda _: True)
    calls = matrix_calls.MatrixCalls(service, root)
    request_id, purpose, greeting = noticeplace_calls._request(PAYLOAD)
    args = dict(user_id='owner', **DEST, purpose=purpose, greeting=greeting,
                request_id=request_id, confirm=True, _fence_generation=GEN,
                _scope_authority=matrix_calls._NOTICEPLACE_SCOPE_AUTHORITY)
    call_id = str(uuid.uuid5(uuid.NAMESPACE_URL, 'owner\0'+request_id))
    monkeypatch.setattr(matrix_calls, 'calls_for', lambda _: calls)
    def close():
        return noticeplace_calls.noticeplace_close(service, 'owner', FENCED_PAYLOAD)
    return service, root, calls, args, call_id, close, worker


def test_closed_request_is_durable_and_late_original_post_cannot_start(setup):
    service, root, calls, args, call_id, close, worker = setup
    first = close()
    assert first['outcome'] == 'closed_without_admission'
    assert first['safe_to_fallback'] is True and first['call_id'] == call_id
    assert first['request_id'] == args['request_id']
    assert first == close()
    # Existing Notice Place retries use delivery identity, not mutable text.
    assert first == noticeplace_calls.noticeplace_close(service, 'owner',
        dict(FENCED_PAYLOAD, title='Different synthetic text'))
    another = noticeplace_calls.noticeplace_close(service, 'owner',
        dict(FENCED_PAYLOAD, delivery_key='another-synthetic-delivery'))
    assert another['request_id'] != first['request_id'] and another['call_id'] != call_id
    restarted = matrix_calls.MatrixCalls(service, root)
    with pytest.raises(ValueError, match='closed'):
        restarted.start(**args)
    assert not restarted.active and not (root/call_id/'call.json').exists()
    worker.assert_not_called()


def test_admitted_call_status_does_not_authorize_fallback(setup):
    _, _, calls, args, call_id, close, _ = setup
    admitted = calls.start(**args)
    decision = close()
    assert decision['outcome'] == 'call_exists'
    assert decision['call_id'] == admitted['call_id'] == call_id
    assert decision['status'] == admitted['status']
    assert decision['safe_to_fallback'] is False


def test_unreadable_partial_claim_never_proves_absence(setup):
    _, root, calls, args, call_id, close, worker = setup
    (root/call_id).mkdir(parents=True)
    assert close()['outcome'] == 'unknown'
    assert close()['safe_to_fallback'] is False
    with pytest.raises(ValueError):
        calls.start(**args)
    worker.assert_not_called()


def test_foreign_or_changed_destination_never_reads_or_closes_existing_claim(setup, monkeypatch):
    service, root, calls, args, call_id, close, worker = setup
    assert close()['safe_to_fallback'] is True
    monkeypatch.setenv('USERIO_MATRIX_NOTICE_ROOM', '!changed:invalid')
    with pytest.raises(PermissionError, match='binding'):
        close()
    monkeypatch.setenv('USERIO_MATRIX_NOTICE_ROOM', DEST['room_id'])
    with pytest.raises(PermissionError,match='binding'):
        noticeplace_calls.noticeplace_close(service,'foreign',FENCED_PAYLOAD)
    foreign = noticeplace_calls.noticeplace_close(service, 'foreign',
        dict(FENCED_PAYLOAD,expected_binding=dict(actor_id='foreign',**DEST)))
    assert foreign['call_id'] != call_id  # independent actor namespace, no foreign receipt
    assert foreign['request_id'] == args['request_id']
    assert not (root/call_id/'call.json').exists()
    worker.assert_not_called()


def test_race_between_separate_managers_has_only_one_admission_winner(setup):
    service, root, calls, args, call_id, close, worker = setup
    other_manager = matrix_calls.MatrixCalls(service, root)
    barrier = threading.Barrier(2)
    def admit():
        barrier.wait(2)
        try:
            return other_manager.start(**args)['status']
        except ValueError:
            return 'refused'
    def settle():
        barrier.wait(2)
        return close()
    with ThreadPoolExecutor(max_workers=2) as executor:
        admission = executor.submit(admit)
        closure = executor.submit(settle)
        admitted = admission.result(timeout=3)
        decision = closure.result(timeout=3)
    if decision['safe_to_fallback']:
        assert admitted == 'refused'
        assert not (root/call_id/'call.json').exists()
        worker.assert_not_called()
    else:
        assert decision['outcome'] in {'unknown', 'call_exists'}
        assert admitted == 'accepted'
        assert (root/call_id/'call.json').is_file()
    assert not ((root/call_id/'call.json').exists() and (root/call_id/'closed.json').exists())



@pytest.mark.parametrize('contents', ['{', '[]', '{}'])
def test_malformed_closure_is_unknown(setup, contents):
    _, root, calls, args, call_id, close, worker = setup
    (root/call_id).mkdir(parents=True)
    (root/call_id/'closed.json').write_text(contents)
    assert close()['outcome'] == 'unknown'
    assert not close()['safe_to_fallback']
    with pytest.raises(ValueError):
        calls.start(**args)
    worker.assert_not_called()


def test_fsync_failure_cannot_return_safe_until_durable_retry(setup, monkeypatch):
    _, root, _, _, call_id, close, worker = setup
    sync = matrix_calls._sync_claim
    monkeypatch.setattr(matrix_calls, '_sync_claim', Mock(side_effect=OSError('synthetic I/O')))
    assert close()['outcome'] == 'unknown'
    assert (root/call_id/'closed.json').is_file()
    assert not close()['safe_to_fallback']
    monkeypatch.setattr(matrix_calls, '_sync_claim', sync)
    assert close()['outcome'] == 'closed_without_admission'
    worker.assert_not_called()


def test_close_while_original_is_in_preflight_prevents_late_admission(setup, monkeypatch):
    _, root, calls, args, call_id, close, worker = setup
    preflight, release = threading.Event(), threading.Event()
    def delayed(*a, **k):
        preflight.set()
        assert release.wait(3)
        return {'user_id':'@a:invalid'}
    monkeypatch.setattr(matrix_calls, 'request_json', delayed)
    with ThreadPoolExecutor(max_workers=1) as executor:
        late = executor.submit(calls.start, **args)
        try:
            assert preflight.wait(2)
            assert close()['safe_to_fallback']
        finally:
            release.set()
        with pytest.raises(ValueError, match='closed'):
            late.result(3)
    assert not (root/call_id/'call.json').exists()
    worker.assert_not_called()


def test_admission_sync_failure_never_starts_worker_or_permits_fallback(setup, monkeypatch):
    _, _, calls, args, _, close, worker = setup
    monkeypatch.setattr(matrix_calls, '_sync_claim', Mock(side_effect=OSError('synthetic I/O')))
    with pytest.raises(OSError):
        calls.start(**args)
    assert close()['outcome'] == 'call_exists'
    assert close()['safe_to_fallback'] is False
    worker.assert_not_called()


def test_close_before_or_after_routing_change_is_not_rebound(setup, tmp_path, monkeypatch):
    service, root, calls, _, _, _, worker = setup
    binding = dict(DEST, participants=['@a:invalid', '@b:invalid'])
    config = tmp_path/'routes.json'
    config.write_text(json.dumps({'routes':[dict(binding,user_id='qa-owner')]}))
    config.chmod(0o600)
    monkeypatch.setenv('USERIO_MATRIX_NOTICE_ROUTES_FILE', str(config))
    payload = dict(FENCED_PAYLOAD, destination=binding)
    with pytest.raises(PermissionError):
        noticeplace_calls.noticeplace_close(service, 'owner', payload)
    assert not any(p.is_dir() for p in root.iterdir())
    first = noticeplace_calls.noticeplace_close(service, 'owner', payload, machine_authorized=True)
    assert first['safe_to_fallback'] and first['destination'] == binding
    assert first['receipt_type'] == 'noticeplace-matrix-close-fenced-v1'
    config.write_text(json.dumps({'routes':[dict(binding,user_id='different-owner')]}))
    with pytest.raises(ValueError, match='conflict'):
        noticeplace_calls.noticeplace_close(service, 'owner', payload, machine_authorized=True)
    worker.assert_not_called()


def test_public_caller_cannot_inject_admission_namespace(setup):
    _, root, calls, args, _, _, worker = setup
    with pytest.raises(PermissionError, match='server-controlled'):
        calls.close_noticeplace(user_id='owner', **DEST, request_id=args['request_id'],
                                request_scope='foreign', _scope_authority='fake')
    assert not any(p.is_dir() for p in root.iterdir())
    worker.assert_not_called()



def test_duplicate_receipt_field_and_existing_partial_record_never_release(setup):
    _, root, _, _, call_id, close, worker = setup
    assert close()['safe_to_fallback']
    folder = root/call_id
    closed = folder/'closed.json'
    original = closed.read_text()
    closed.write_text(original.replace('{', '{"schema":"foreign",', 1))
    assert close()['outcome'] == 'unknown'
    closed.write_text(original)
    (folder/'call.json').write_text('{}')
    assert close()['outcome'] == 'unknown'
    worker.assert_not_called()


def test_delayed_original_in_separate_process_is_fenced(setup, tmp_path):
    import os
    from pathlib import Path
    import subprocess
    import sys
    import time

    _, root, _, args, call_id, close, _ = setup
    ready, released, dialed = (tmp_path/name for name in ('ready','released','dialed'))
    code = r'''
import json, sys, time
from pathlib import Path
from unittest.mock import Mock
from universal_userio import matrix_calls

root, ready, released, dialed = map(Path, sys.argv[1:5])
args = json.loads(sys.argv[5])
args['_scope_authority'] = matrix_calls._NOTICEPLACE_SCOPE_AUTHORITY
matrix_calls._store_mount_is_rw = lambda _: True
service = Mock()
service._store.default_user_id = 'owner'
service._store.capability_enabled.return_value = True
service._store.ai_settings.return_value = None
service._store.accounts.return_value = [{'id': args['account_ref'], 'provider':'matrix',
    'enabled':True,'display_name':'@a:invalid','credential_ref':'connector:synthetic'}]
matrix_calls.control_route = lambda **kw: None
matrix_calls.ConnectorSecrets.load = lambda *a, **k: {
    'homeserver':'https://invalid','access_token':'fixture','matrix_user_id':'@a:invalid'}
def preflight(*a, **k):
    ready.touch()
    deadline = time.monotonic()+4
    while not released.exists():
        assert time.monotonic()<deadline
        time.sleep(.01)
    return {'user_id':'@a:invalid'}
matrix_calls.request_json = preflight
matrix_calls.MatrixCalls._run = lambda *a: dialed.touch()
calls = matrix_calls.MatrixCalls(service, root)
try:
    calls.start(**args)
except ValueError as error:
    assert str(error) == 'call request closed'
else:
    raise AssertionError('late original was admitted')
'''
    env = dict(os.environ, PYTHONPATH=str(Path(matrix_calls.__file__).resolve().parents[1]),
               PYTHONDONTWRITEBYTECODE='1')
    with subprocess.Popen([sys.executable, '-c', code, str(root), str(ready), str(released),
                           str(dialed), json.dumps({k:v for k,v in args.items() if k!='_scope_authority'})],
                          env=env, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE) as child:
        try:
            deadline = time.monotonic()+4
            while not ready.exists():
                assert child.poll() is None and time.monotonic()<deadline
                time.sleep(.01)
            assert close()['safe_to_fallback']
        finally:
            released.touch()
            out, err = child.communicate(timeout=5)
        assert child.returncode == 0, (out, err)
    assert not dialed.exists() and not (root/call_id/'call.json').exists()


def test_http_close_uses_exact_noticeplace_token_and_send_capability(tmp_path, monkeypatch):
    from http.server import ThreadingHTTPServer
    from urllib.error import HTTPError
    from urllib.request import Request, urlopen
    from universal_userio.http_api import handler
    from universal_userio.service import UserIOService
    from universal_userio.store import SQLiteUserIOStore
    service = UserIOService(SQLiteUserIOStore(tmp_path/'db.sqlite3'), Mock(), Mock())
    monkeypatch.setenv('USERIO_MATRIX_NOTICE_TOKEN', 'synthetic-token')
    settle = Mock(return_value={'receipt_type':'noticeplace-matrix-close-fenced-v1',
                                'outcome':'closed_without_admission','safe_to_fallback':True})
    admission = Mock(return_value={'receipt_type':'noticeplace-matrix-admission-fenced-v1'})
    legacy = Mock(return_value={'answered':True})
    monkeypatch.setattr(noticeplace_calls, 'noticeplace_close', settle)
    monkeypatch.setattr(noticeplace_calls, 'noticeplace_fenced_call', admission)
    monkeypatch.setattr(noticeplace_calls, 'noticeplace_call', legacy)
    with ThreadingHTTPServer(('127.0.0.1', 0), handler(service, token='owner-test-token')) as server:
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        def request(token, path='fenced-v1/close'):
            suffix = '/'+path if path else ''
            req = Request(f'http://127.0.0.1:{server.server_port}/v1/calls/matrix/noticeplace{suffix}',
                          data=json.dumps(FENCED_PAYLOAD).encode(), headers={'Authorization':'Bearer '+token,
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
            assert legacy.call_args.kwargs == {'channel':'matrix','machine_authorized':True}
            admission.assert_not_called()
            assert request('synthetic-token', 'fenced-v1') == (200, admission.return_value)
            assert admission.call_args.kwargs == {'machine_authorized':True}
            assert admission.call_args.args[-1] == FENCED_PAYLOAD
            assert request('synthetic-token') == (200, settle.return_value)
            assert settle.call_args.kwargs == {'machine_authorized':True}
            assert request('owner-test-token')[0] == 200
            assert settle.call_args.kwargs == {'machine_authorized':False}
            service._store.set_user_capability('send', False)
            assert request('synthetic-token') == (403, {'error':'send_capability_disabled'})
            assert settle.call_count == 2
            assert request('synthetic-token', 'fenced-v1') == (403, {'error':'send_capability_disabled'})
            assert admission.call_count == 1
        finally:
            server.shutdown()
            thread.join(2)
