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
    monkeypatch.setattr(release, 'assert_idle', lambda: None)
    with pytest.raises(RuntimeError, match='receipt'):
        release.rollback_completed_backend(receipt_directory=tmp_path / 'missing',
            outcome_directory=tmp_path / 'outcome', expected_container='a' * 64)


@pytest.mark.parametrize('readiness,ready_after', [(None, 0), (None, 75), (420, 350)])
@pytest.mark.parametrize('interruption', ['none', 'before_rename', 'rename', 'create', 'start', 'health', 'compose', 'receipt'])
def test_receipt_rollback_real_entrypoint_disposable(release, tmp_path, monkeypatch, interruption, readiness, ready_after):
    root = tmp_path / 'backups'
    root.mkdir(mode=0o700)
    source = root / 'release'
    source.mkdir(mode=0o700)
    config = tmp_path / 'config'
    config.mkdir()
    old_compose = b'{"services":{"backend":{"image":"oldtag"}}}'
    installed = json.dumps({'services': {'backend': {'image': 'newtag'}}}, indent=2).encode()
    (config / 'compose.host.json').write_bytes(installed)
    processes = {'processes': [{'name': 'telegram', 'environment': {'USERIO_API_TOKEN': 'synthetic'}}]}
    if readiness is not None:
        processes['readiness_timeout_seconds'] = readiness
    (config / 'processes.json').write_text(json.dumps(processes))
    candidate_id = 'a' * 64
    old = {'Id': 'oldid', 'Image': 'oldimage', 'Config': {'Image': 'oldimmutable'}, 'HostConfig': {'NetworkMode': 'host'}, 'Mounts': []}
    new = {'Id': candidate_id, 'Image': 'newimage', 'Config': release._backend_replacement_config(old['Config'], image='newtag', revision='rev'), 'HostConfig': {'NetworkMode': 'host'}, 'Mounts': [], 'State': {'Status': 'exited', 'Running': False}}
    other = {'Id': 'other', 'Image': 'otherimage', 'Config': {}, 'HostConfig': {}}
    receipt = {'status': 'installed', 'container_id': candidate_id, 'image_id': 'newimage', 'previous_image_id': 'oldimage', 'image': 'newtag', 'revision': 'rev', 'compose_sha256': hashlib.sha256(installed).hexdigest()}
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
    state = {'current': copy.deepcopy(new), 'idle': 0, 'ops': [], 'parked': None, 'interrupted': False}
    images = {'oldtag': 'oldimage', 'oldimmutable': 'oldimage', 'different-oldtag': 'wrongimage'}
    def archive_image(ref):
        if ref not in images:
            raise RuntimeError('image metadata is missing or ambiguous')
        return b'', {'Id': images[ref]}
    monkeypatch.setattr(release, '_archive_image', archive_image)
    def inspect(name):
        value = state['current'] if name == 'userio-backend' else state['parked'] if name.startswith('userio-backend-failed-') else other
        if value is None: raise RuntimeError('container missing')
        return b'', copy.deepcopy(value)
    monkeypatch.setattr(release, '_archive_container', inspect)
    monkeypatch.setattr(release, '_rollback_current_container', lambda: copy.deepcopy(state['current']))
    monkeypatch.setattr(release, '_rollback_lookup_container', lambda _: copy.deepcopy(state['parked']))
    def interrupt(point):
        if interruption == point and not state['interrupted']:
            state['interrupted'] = True
            raise RuntimeError('synthetic interruption')
    monkeypatch.setattr(release, 'assert_idle', lambda: state.update(idle=state['idle'] + 1))
    def command(args, **kwargs):
        if args[1] == 'rename':
            interrupt('before_rename')
            state['ops'].append(args[:2])
            state['parked'], state['current'] = state['current'], None
            interrupt('rename')
        if args[1] == 'start':
            state['ops'].append(args[:2])
            state['current']['State'] = {'Status': 'running', 'Running': True}
            interrupt('start')
    monkeypatch.setattr(release, 'command', command)
    clock = [0.]
    monkeypatch.setattr(release.time, 'monotonic', lambda: clock[0])
    monkeypatch.setattr(release.time, 'sleep', lambda seconds: clock.__setitem__(0, clock[0] + seconds))
    def health(*a, **k):
        interrupt('health')
        return SimpleNamespace(returncode=int(clock[0] < ready_after))
    monkeypatch.setattr(release.subprocess, 'run', health)
    class Accounts:
        def __enter__(self): return self
        def __exit__(self, *args): pass
        def read(self): return b'{"accounts":[{"id":"one"}]}'
    monkeypatch.setattr(urllib.request, 'urlopen', lambda *a, **k: Accounts())
    def docker_request(self, method, path, body, headers):
        state['body'] = json.loads(body)
    monkeypatch.setattr(http.client.HTTPConnection, 'request', docker_request)
    def response(self):
        config_body = copy.deepcopy(state['body'])
        host = config_body.pop('HostConfig')
        state['current'] = {**copy.deepcopy(old), 'Config': config_body, 'HostConfig': host,
                            'Id': 'restored', 'State': {'Status': 'created', 'Running': False}}
        interrupt('create')
        return SimpleNamespace(status=201, read=lambda: b'{"Id":"restored"}')
    monkeypatch.setattr(http.client.HTTPConnection, 'getresponse', response)
    monkeypatch.setattr(http.client.HTTPConnection, 'close', lambda self: None)
    outcome = root / 'rollback'
    if interruption == 'none' and ready_after == 0:
        config_path = config / 'processes.json'
        config_path.write_text(json.dumps(dict(processes, readiness_timeout_seconds=True)))
        with pytest.raises(ValueError, match='readiness_timeout_seconds'):
            release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id)
        assert not outcome.exists() and not state['ops']
        config_path.unlink()
        with pytest.raises(FileNotFoundError):
            release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id)
        assert not outcome.exists() and not state['ops']
        config_path.write_text(json.dumps(processes))
    for ref in ('oldtag', 'oldimmutable'):
        for value in ('wrongimage', None):
            saved_image = images.pop(ref)
            if value is not None:
                images[ref] = value
            with pytest.raises(RuntimeError):
                release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id)
            assert not outcome.exists() and not state['ops']
            assert (config / 'compose.host.json').read_bytes() == installed
            images[ref] = saved_image
    for name, mutate in (
        ('baseline.json', lambda x: x['backend']['Config'].update(Env=['CHANGED=1'])),
        ('baseline.json', lambda x: x['backend'].update(Mounts=[{'Destination': '/changed'}])),
        ('compose.host.json', lambda x: x['services']['backend'].update(image='different-oldtag')),
    ):
        p = source / name
        saved = p.read_bytes()
        value = json.loads(saved)
        mutate(value)
        p.write_text(json.dumps(value))
        with pytest.raises(RuntimeError, match='provenance|compose'):
            release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id)
        assert not outcome.exists() and not state['ops']
        p.write_bytes(saved)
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
    original_replace = release.os.replace
    def replace(src, dst):
        original_replace(src, dst)
        interrupt('compose')
    monkeypatch.setattr(release.os, 'replace', replace)
    original_private_json = release.private_json
    def private_json(path, value):
        if path.name == 'receipt.json': interrupt('receipt')
        return original_private_json(path, value)
    monkeypatch.setattr(release, 'private_json', private_json)
    before = list(state['ops'])
    observation = release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id, inspect_only=True)
    assert observation['status'] == 'no_intent' and not outcome.exists() and state['ops'] == before
    if interruption != 'none':
        with pytest.raises(RuntimeError, match='synthetic interruption'):
            release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id)
        if interruption in {'before_rename', 'rename', 'create'}:
            before = list(state['ops'])
            observed = release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id, inspect_only=True)
            assert observed['status'] == 'interrupted' and state['ops'] == before
        if interruption == 'rename':
            p = source / 'baseline.json'
            saved = p.read_bytes()
            value = json.loads(saved)
            value['backend']['Config']['Env'] = ['CHANGED=1']
            p.write_text(json.dumps(value))
            with pytest.raises(RuntimeError, match='evidence|provenance'):
                release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id)
            p.write_bytes(saved)
    result = release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id)
    assert result['status'] == 'restored' and state['idle'] >= 1
    assert clock[0] >= ready_after
    assert state['ops'] == [['docker', 'rename'], ['docker', 'start']]
    assert (source / 'receipt.json').read_bytes() == original_receipt
    assert (config / 'compose.host.json').read_bytes() == old_compose
    assert release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id) == result
    assert len(state['ops']) == 2
    observed = release.rollback_completed_backend(receipt_directory=source, outcome_directory=outcome, expected_container=candidate_id, inspect_only=True)
    assert observed['status'] == 'verified_running' and len(state['ops']) == 2
