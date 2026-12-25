"""Synthetic generation-pin guards for the versioned Notice Place Matrix routes."""
import json
import os
import threading
from unittest.mock import Mock

import pytest
from universal_userio import matrix_calls, noticeplace_calls
from test_matrix_request_closure import setup, PAYLOAD, DEST


GEN = '0123456789abcdef0123456789abcdef'
OTHER = 'fedcba9876543210fedcba9876543210'
MARKER = '.noticeplace-matrix-generation'


@pytest.fixture
def provisioned(setup, monkeypatch):
    service, root, calls, args, call_id, close, worker = setup
    assert (root/MARKER).read_text() == GEN+'\n'
    return service, root, calls, args, call_id, worker


def fenced_payload(**patch):
    return dict(PAYLOAD, store_generation=GEN, **patch)


@pytest.mark.parametrize('invalid', [None, '', 'bad', OTHER])
def test_missing_or_mismatched_pin_never_admits_or_closes(provisioned, monkeypatch, invalid):
    service, root, _, _, call_id, worker = provisioned
    provider = Mock(side_effect=AssertionError('provider must not be contacted'))
    monkeypatch.setattr(matrix_calls, 'request_json', provider)
    payload = dict(PAYLOAD)
    if invalid is not None:
        payload['store_generation'] = invalid
    with pytest.raises(PermissionError):
        noticeplace_calls.noticeplace_fenced_call(service, 'owner', payload)
    with pytest.raises(PermissionError):
        noticeplace_calls.noticeplace_close(service, 'owner', payload)
    assert not (root/call_id).exists()
    worker.assert_not_called()
    provider.assert_not_called()


@pytest.mark.parametrize('mutation', ['missing','malformed','public','symlink','hardlink','unmounted'])
def test_invalid_store_provisioning_never_writes_claim(provisioned, monkeypatch, tmp_path, mutation):
    service, root, _, _, call_id, worker = provisioned
    marker = root/MARKER
    if mutation == 'missing':
        marker.unlink()
    elif mutation == 'malformed':
        marker.write_text(GEN+'\nextra')
    elif mutation == 'public':
        marker.chmod(0o644)
    elif mutation in ('symlink','hardlink'):
        real = tmp_path/'foreign-marker'
        real.write_text(GEN+'\n')
        real.chmod(0o600)
        marker.unlink()
        if mutation == 'symlink':
            marker.symlink_to(real)
        else:
            os.link(real, marker)
    else:
        monkeypatch.setattr(matrix_calls, '_store_mount_is_rw', lambda _: False, raising=False)
    provider = Mock(side_effect=AssertionError('provider must not be contacted'))
    monkeypatch.setattr(matrix_calls, 'request_json', provider)
    for method in (noticeplace_calls.noticeplace_fenced_call, noticeplace_calls.noticeplace_close):
        with pytest.raises(PermissionError):
            method(service, 'owner', fenced_payload())
    assert not (root/call_id).exists()
    worker.assert_not_called()
    provider.assert_not_called()


def test_missing_parent_is_not_created(setup, monkeypatch, tmp_path):
    service, _, _, _, _, _, worker = setup
    root = tmp_path/'not-created'/'calls'
    calls = matrix_calls.MatrixCalls(service, root)
    monkeypatch.setattr(matrix_calls, 'calls_for', lambda _: calls)
    monkeypatch.setattr(matrix_calls, '_store_mount_is_rw', lambda _: True, raising=False)
    for method in (noticeplace_calls.noticeplace_fenced_call, noticeplace_calls.noticeplace_close):
        with pytest.raises(PermissionError):
            method(service, 'owner', fenced_payload())
    assert not root.parent.exists()
    worker.assert_not_called()


def test_legacy_endpoint_with_pin_does_not_return_versioned_proof(provisioned, monkeypatch):
    service, root, calls, _, call_id, _ = provisioned
    def answer(record, *_):
        record.update(status='active', answered=True)
        calls._save(record)
    monkeypatch.setattr(calls, '_run', answer)
    monkeypatch.setattr(threading.Thread, 'start', lambda thread:thread._target(*thread._args))
    legacy = noticeplace_calls.noticeplace_call(service, 'owner', fenced_payload(expected_binding={'actor_id':'ignored-legacy-field'}))
    assert legacy['answered'] and 'receipt_type' not in legacy
    assert 'store_generation' not in calls.get(call_id, 'owner')
    with pytest.raises((PermissionError, ValueError), match='generation|conflict'):
        noticeplace_calls.noticeplace_fenced_call(service, 'owner', fenced_payload())
    assert not noticeplace_calls.noticeplace_close(service, 'owner', fenced_payload())['safe_to_fallback']


def test_versioned_result_binds_exact_identity_and_generation(provisioned, monkeypatch):
    service, root, calls, args, call_id, _ = provisioned
    def answer(record, *_):
        record.update(status='active', answered=True)
        calls._save(record)
    monkeypatch.setattr(calls, '_run', answer)
    monkeypatch.setattr(threading.Thread, 'start', lambda thread:thread._target(*thread._args))
    admitted = noticeplace_calls.noticeplace_fenced_call(service, 'owner', fenced_payload())
    assert admitted['receipt_type'] == 'noticeplace-matrix-admission-fenced-v1'
    assert admitted['store_generation'] == GEN and admitted['request_id'] == args['request_id']
    assert admitted['call_id'] == call_id and all(admitted[key] == value for key,value in DEST.items())
    assert calls.get(call_id, 'owner')['store_generation'] == GEN
    decision = noticeplace_calls.noticeplace_close(service, 'owner', fenced_payload())
    assert decision['receipt_type'] == 'noticeplace-matrix-close-fenced-v1'
    assert decision['store_generation'] == GEN and decision['call_id'] == call_id
    assert decision['outcome'] == 'call_exists' and not decision['safe_to_fallback']
    (root/MARKER).write_text(OTHER+'\n')
    payload = dict(PAYLOAD, store_generation=OTHER)
    with pytest.raises((PermissionError, ValueError), match='generation|conflict'):
        noticeplace_calls.noticeplace_fenced_call(service, 'owner', payload)
    with pytest.raises((PermissionError, ValueError), match='generation|conflict'):
        noticeplace_calls.noticeplace_close(service, 'owner', payload)


def test_old_closure_without_generation_remains_a_fence_not_safe_proof(provisioned):
    service, root, _, args, call_id, worker = provisioned
    folder = root/call_id
    folder.mkdir()
    prior = dict(schema='noticeplace-matrix-close-v1', request_id=args['request_id'], call_id=call_id,
                 binding=dict(user_id='owner', **DEST, participants=None, request_scope=None))
    (folder/'closed.json').write_text(json.dumps(prior))
    assert not noticeplace_calls.noticeplace_close(service, 'owner', fenced_payload())['safe_to_fallback']
    with pytest.raises(ValueError, match='conflict'):
        noticeplace_calls.noticeplace_fenced_call(service, 'owner', fenced_payload())
    assert not (folder/'call.json').exists()
    worker.assert_not_called()


def test_generation_change_during_preflight_cannot_admit(provisioned, monkeypatch):
    service, root, _, _, call_id, worker = provisioned
    def changed(*a, **k):
        (root/MARKER).write_text(OTHER+'\n')
        return {'user_id':'@a:invalid'}
    monkeypatch.setattr(matrix_calls, 'request_json', changed)
    with pytest.raises(PermissionError, match='generation|store'):
        noticeplace_calls.noticeplace_fenced_call(service, 'owner', fenced_payload())
    assert not (root/call_id).exists()
    worker.assert_not_called()


def test_duplicate_admitted_record_cannot_return_fallback(provisioned):
    service, root, calls, args, call_id, worker = provisioned
    calls.start(**args)
    calls.active.pop(call_id, None)
    path = root/call_id/'call.json'
    text = path.read_text()
    # A duplicate status cannot be accepted as an authoritative terminal frame.
    path.write_text(text[:-1]+',"status":"unanswered"}')
    with pytest.raises(ValueError, match='conflict'):
        noticeplace_calls.noticeplace_fenced_call(service, 'owner', fenced_payload())


def test_marker_replaced_with_same_content_during_preflight_is_rejected(provisioned, monkeypatch):
    service, root, _, _, call_id, worker = provisioned
    def replaced(*a, **k):
        replacement = root/'replacement'
        replacement.write_text(GEN+'\n')
        replacement.chmod(0o600)
        replacement.replace(root/MARKER)
        return {'user_id':'@a:invalid'}
    monkeypatch.setattr(matrix_calls, 'request_json', replaced)
    with pytest.raises(PermissionError, match='generation|store'):
        noticeplace_calls.noticeplace_fenced_call(service, 'owner', fenced_payload())
    assert not (root/call_id).exists()
    worker.assert_not_called()


def test_generic_start_cannot_accept_fence_generation_without_server_authority(provisioned):
    _, root, calls, args, call_id, worker = provisioned
    with pytest.raises(PermissionError, match='server-controlled'):
        calls.start(**dict(args, _scope_authority='fake'))
    assert not (root/call_id).exists()
    worker.assert_not_called()


@pytest.mark.parametrize(('mount_options','fs_options','mountpoint_match','duplicate','expected'),[
    ('rw','rw',True,False,True), ('ro','rw',True,False,False),
    ('rw','ro',True,False,False), ('rw','rw',False,False,False),
    ('rw','rw',True,True,False)])
def test_exact_rw_mountinfo_guard(tmp_path, monkeypatch, mount_options, fs_options,
                                 mountpoint_match, duplicate, expected):
    from pathlib import Path
    dev = tmp_path.stat().st_dev
    path = tmp_path if mountpoint_match else tmp_path.parent
    line = f'42 1 {os.major(dev)}:{os.minor(dev)} / {path} {mount_options} - ext4 fixture {fs_options}\n'
    if duplicate:
        line += line
    read_text = Path.read_text
    def synthetic(path, *args, **kw):
        return line if str(path) == '/proc/self/mountinfo' else read_text(path,*args,**kw)
    monkeypatch.setattr(Path, 'read_text', synthetic)
    assert matrix_calls._store_mount_is_rw(tmp_path) is expected


def test_symlinked_negative_receipt_never_authorizes_fallback(provisioned, tmp_path):
    service, root, _, _, call_id, worker = provisioned
    first = noticeplace_calls.noticeplace_close(service, 'owner', fenced_payload())
    assert first['safe_to_fallback']
    path = root/call_id/'closed.json'
    detached = tmp_path/'detached-closure'
    path.rename(detached)
    path.symlink_to(detached)
    assert not noticeplace_calls.noticeplace_close(service, 'owner', fenced_payload())['safe_to_fallback']
    worker.assert_not_called()


@pytest.mark.parametrize('replace_root', [False, True])
def test_store_replaced_between_absence_and_admission_is_rejected_before_claim(
        provisioned, monkeypatch, replace_root):
    service, root, calls, _, call_id, worker = provisioned
    provider = Mock(side_effect=AssertionError('provider must not be contacted'))
    monkeypatch.setattr(matrix_calls, 'request_json', provider)
    def replaced(*a, **k):
        if replace_root:
            root.rename(root.with_name('previous-calls'))
            root.mkdir(mode=0o700)
        replacement = root/'replacement'
        replacement.write_text(GEN+'\n')
        replacement.chmod(0o600)
        replacement.replace(root/MARKER)
        raise KeyError('call not found')
    monkeypatch.setattr(calls, 'get_fenced', replaced)
    with pytest.raises(PermissionError, match='generation|store'):
        noticeplace_calls.noticeplace_fenced_call(service, 'owner', fenced_payload())
    assert not (root/call_id).exists()
    worker.assert_not_called()
    provider.assert_not_called()
