import importlib.util
import json
import copy
import hashlib
import http.client
import urllib.request
from types import SimpleNamespace
from pathlib import Path
import pytest


@pytest.fixture
def release():
    p = Path(__file__).resolve().parents[1] / 'scripts/container_release.py'
    spec = importlib.util.spec_from_file_location('receipt_rollback_test', p)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_validate_exact_receipt_baseline_and_exited_candidate(release):
    old = {'Id': 'old', 'Image': 'oldimage', 'Config': {'Image': 'oldtag'}, 'HostConfig': {}, 'Mounts': []}
    baseline = {'backend': old}
    receipt = {'status': 'installed', 'container_id': 'candidate', 'image_id': 'newimage', 'previous_image_id': 'oldimage'}
    candidate = {'Id': 'candidate', 'Image': 'newimage', 'State': {'Status': 'exited'}}
    assert release.validate_receipt_rollback(baseline, receipt, candidate, 'oldimage')['Id'] == 'old'
    for changed in ({**candidate, 'Id': 'newer'}, {**candidate, 'Image': 'newer'},
                    {**candidate, 'State': {'Status': 'restarting'}}):
        with pytest.raises(RuntimeError):
            release.validate_receipt_rollback(baseline, receipt, changed, 'oldimage')
    with pytest.raises(RuntimeError):
        release.validate_receipt_rollback(baseline, receipt, candidate, 'different')


def test_real_rollback_entrypoint_requires_exact_completed_receipt(release, tmp_path, monkeypatch):
    monkeypatch.setattr(release, 'ROLLBACK_BACKUP_ROOT', tmp_path)
    monkeypatch.setattr(release, 'BACKEND_RELEASE_LOCK', tmp_path / 'lock')
    monkeypatch.setattr(release.os, 'getuid', lambda: 0)
    with pytest.raises(RuntimeError, match='receipt'):
        release.rollback_completed_backend(receipt_directory=tmp_path / 'missing',
            outcome_directory=tmp_path / 'outcome', expected_container='a' * 64)


def test_receipt_rollback_real_entrypoint_disposable(release, tmp_path, monkeypatch):
    root = tmp_path / 'backups'
    root.mkdir(mode=0o700)
    source = root / 'release'
    source.mkdir(mode=0o700)
    config = tmp_path / 'config'
    config.mkdir()
    old_compose = b'{"services":{"backend":{"image":"oldtag"}}}'
    installed = json.dumps({'services': {'backend': {'image': 'newtag'}}}, indent=2).encode()
    (config / 'compose.host.json').write_bytes(installed)
    (config / 'processes.json').write_text(json.dumps({'processes': [{'name': 'telegram', 'environment': {'USERIO_API_TOKEN': 'synthetic'}}]}))
    candidate_id = 'a' * 64
    old = {'Id': 'oldid', 'Image': 'oldimage', 'Config': {'Image': 'oldtag'}, 'HostConfig': {'NetworkMode': 'host'}, 'Mounts': []}
    new = {'Id': candidate_id, 'Image': 'newimage', 'Config': {'Image': 'newtag'}, 'HostConfig': {'NetworkMode': 'host'}, 'Mounts': [], 'State': {'Status': 'exited', 'Running': False}}
    other = {'Id': 'other', 'Image': 'otherimage', 'Config': {}, 'HostConfig': {}}
    receipt = {'status': 'installed', 'container_id': candidate_id, 'image_id': 'newimage', 'previous_image_id': 'oldimage', 'image': 'newtag', 'revision': 'rev'}
    docs = {'baseline.json': json.dumps({'backend': old, 'image_id': 'newimage', 'others': {'userio-frontend': other, 'userio-voice': other}, 'account_ids': ['one']}).encode(),
            'intent.json': json.dumps({'revision': 'rev', 'image_id': 'newimage', 'expected_container': 'oldid'}).encode(),
            'candidate.json': json.dumps(new).encode(), 'receipt.json': json.dumps(receipt).encode(), 'compose.host.json': old_compose}
    for name, data in docs.items():
        p = source / name
        p.write_bytes(data)
        p.chmod(0o600)
    monkeypatch.setattr(release, 'stat', SimpleNamespace(S_IMODE=__import__('stat').S_IMODE))
    original_receipt = (source / 'receipt.json').read_bytes()
    monkeypatch.setattr(release, 'ROLLBACK_BACKUP_ROOT', root)
    monkeypatch.setattr(release, 'BACKEND_RELEASE_LOCK', tmp_path / 'lock')
    monkeypatch.setattr(release, 'CONFIG', config)
    monkeypatch.setattr(release, 'BACKEND_WHATSAPP_PORT', 0)
    monkeypatch.setattr(release.os, 'getuid', lambda: 0)
    state = {'current': copy.deepcopy(new), 'idle': 0, 'ops': []}
    monkeypatch.setattr(release, '_archive_image', lambda _: (b'', {'Id': 'oldimage'}))
    monkeypatch.setattr(release, '_archive_container', lambda name: (b'', copy.deepcopy(state['current'] if name == 'userio-backend' else new if name.startswith('userio-backend-failed-') else other)))
    monkeypatch.setattr(release, 'assert_idle', lambda: state.update(idle=state['idle'] + 1))
    def command(args, **kwargs):
        state['ops'].append(args[:2])
        if args[1] == 'start':
            state['current']['State'] = {'Status': 'running', 'Running': True}
    monkeypatch.setattr(release, 'command', command)
    monkeypatch.setattr(release.subprocess, 'run', lambda *a, **k: SimpleNamespace(returncode=0))
    class Accounts:
        def __enter__(self): return self
        def __exit__(self, *args): pass
        def read(self): return b'{"accounts":[{"id":"one"}]}'
    monkeypatch.setattr(urllib.request, 'urlopen', lambda *a, **k: Accounts())
    monkeypatch.setattr(http.client.HTTPConnection, 'request', lambda self, *a, **k: None)
    def response(self):
        state['current'] = {**copy.deepcopy(old), 'Id': 'restored', 'State': {'Status': 'created', 'Running': False}}
        return SimpleNamespace(status=201, read=lambda: b'{"Id":"restored"}')
    monkeypatch.setattr(http.client.HTTPConnection, 'getresponse', response)
    monkeypatch.setattr(http.client.HTTPConnection, 'close', lambda self: None)
    outcome = root / 'rollback'
    state['current']['Id'] = 'newer'
    with pytest.raises(RuntimeError, match='identity conflict'):
        release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id)
    state['current'] = copy.deepcopy(new)
    state['current']['State'] = {'Status': 'running', 'Running': True}
    with pytest.raises(RuntimeError, match='must be exited'):
        release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id)
    state['current'] = copy.deepcopy(new)
    import fcntl
    with (tmp_path / 'lock').open('a') as held:
        fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
        with pytest.raises(RuntimeError, match='another routine'):
            release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id)
    def unsafe_idle(): raise RuntimeError('active call')
    monkeypatch.setattr(release, 'assert_idle', unsafe_idle)
    with pytest.raises(RuntimeError, match='active call'):
        release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id)
    assert not outcome.exists() and not state['ops']
    monkeypatch.setattr(release, 'assert_idle', lambda: state.update(idle=state['idle'] + 1))
    result = release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id)
    assert result['status'] == 'restored' and state['idle'] == 1
    assert state['ops'] == [['docker', 'rename'], ['docker', 'start']]
    assert (source / 'receipt.json').read_bytes() == original_receipt
    assert (config / 'compose.host.json').read_bytes() == old_compose
    assert release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id) == result
    assert len(state['ops']) == 2
