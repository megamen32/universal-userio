"""A revision label is intentional; secret runtime settings must stay exact."""
import copy
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import stat


def test_reviewed_revision_label_does_not_fail_an_otherwise_identical_cutover():
    path = Path(__file__).resolve().parents[1] / 'scripts/container_release.py'
    spec = importlib.util.spec_from_file_location('revision_release', path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    assert 'src/universal_userio/matrix_calls.py' in module.BACKEND_SOURCE_HASH_PATHS
    assert 'src/universal_userio/noticeplace_calls.py' in module.BACKEND_SOURCE_HASH_PATHS
    assert 'src/universal_userio/telegram_calls.py' in module.BACKEND_SOURCE_HASH_PATHS
    assert 'src/universal_userio/telegram_call_relay.py' in module.BACKEND_SOURCE_HASH_PATHS
    assert 'src/universal_userio/agent_channel.py' in module.BACKEND_SOURCE_HASH_PATHS
    previous = {'Image': 'old', 'Labels': {}, 'Env': ['SENTINEL=preserve'],
                'Cmd': ['original-worker'], 'WorkingDir': '/opt/application'}
    frozen = copy.deepcopy(previous)
    expected = module._backend_replacement_config(previous, image='new', revision='reviewed-pin')
    observed = dict(previous, Image='new', Labels={'org.opencontainers.image.revision': 'reviewed-pin'})
    assert observed == expected
    assert previous == frozen
    assert dict(observed, Env=['SENTINEL=changed']) != expected
    assert dict(observed, Cmd=['different-worker']) != expected
    previous['Labels'] = {'owner': 'preserve', 'org.opencontainers.image.revision': 'old-pin'}
    revised = module._backend_replacement_config(previous, image='new', revision='reviewed-pin')
    assert revised['Labels'] == {'owner': 'preserve', 'org.opencontainers.image.revision': 'reviewed-pin'}


def _load_release_module():
    path = Path(__file__).resolve().parents[1] / 'scripts/container_release.py'
    spec = importlib.util.spec_from_file_location('archive_voice_release', path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_backend_handover_does_not_delete_old_container_when_listener_is_busy():
    import socket
    import pytest
    release = _load_release_module()
    with socket.socket() as holder:
        holder.bind(('127.0.0.1', 0))
        holder.listen()
        address = holder.getsockname()
        operations = []
        def api(method, path):
            operations.append((method, path))
        with pytest.raises(RuntimeError, match='listener'):
            release._stop_backend_for_replacement(api, [address], timeout=0)
        assert operations == [('POST', 'containers/userio-backend/stop?t=40')]
        assert holder.fileno() >= 0


def test_backend_handover_removes_old_container_after_listener_released():
    import socket
    release = _load_release_module()
    holder = socket.socket()
    holder.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    holder.bind(('127.0.0.1', 0))
    holder.listen()
    address = holder.getsockname()
    operations = []
    def api(method, path):
        operations.append((method, path))
        if method == 'POST':
            holder.close()
    release._stop_backend_for_replacement(api, [address], timeout=0)
    assert operations == [('POST', 'containers/userio-backend/stop?t=40'),
                          ('DELETE', 'containers/userio-backend')]


def test_backend_listener_snapshot_only_includes_container_processes(monkeypatch):
    release = _load_release_module()
    def output(argv):
        if argv[0] == 'docker':
            return 'PID\n123\n456\n'
        return ('LISTEN 0 128 127.0.0.1:18096 0.0.0.0:* users:(("node",pid=456,fd=8))\n'
                'LISTEN 0 128 127.0.0.1:18111 0.0.0.0:* users:(("node",pid=789,fd=8))')
    monkeypatch.setattr(release, 'output', output)
    assert release._backend_listeners('container') == [('127.0.0.1', 18096)]


def _replacement_fixture(tmp_path, monkeypatch, *, busy, rollback_healthy=True):
    import http.client
    import socket
    import subprocess
    import urllib.request
    from types import SimpleNamespace

    release = _load_release_module()
    config = tmp_path / 'config'
    config.mkdir()
    original = b'{"services":{"backend":{"image":"old"}}}'
    (config / 'compose.host.json').write_bytes(original)
    (config / 'processes.json').write_text(json.dumps({'processes': [
        {'name': 'telegram', 'command': ['/usr/local/bin/userio-telegram-grammers'], 'environment': {'USERIO_API_TOKEN': 'fixture', 'USERIO_CONNECTOR_REACT_JOURNAL_DIR': '/var/lib/universal-userio/telegram-rust/reaction-journal'}}]}))
    monkeypatch.setattr(release, '_verify_reaction_journal', lambda directory, uid: None)
    monkeypatch.setattr(release, 'CONFIG', config)
    monkeypatch.setattr(release, 'BACKEND_SOURCE_HASH_PATHS', ())
    monkeypatch.setattr(release, 'assert_idle', lambda: None)
    monkeypatch.setattr(release.os, 'getuid', lambda: 0)
    monkeypatch.setattr(release, 'repo_git_argv', lambda root, *args: list(args))
    monkeypatch.setattr(release, 'command', lambda *args, **kwargs: None)
    holder = socket.socket()
    holder.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    holder.bind(('127.0.0.1', 0))
    holder.listen()
    address = holder.getsockname()
    host = {'NetworkMode': 'host', 'AutoRemove': False, 'OomKillDisable': False}
    old = {'Id': 'old-id', 'Image': 'old-image', 'State': {'Running': True},
           'HostConfig': host, 'Mounts': [{'Destination': '/var/lib/universal-userio', 'RW': True}], 'Config': {'Image': 'old-tag', 'Labels': {}}}
    other = {'Id': 'other', 'Image': 'other-image', 'Config': {}, 'HostConfig': {}}
    state = {'container': copy.deepcopy(old), 'operations': [], 'health_calls': 0}

    def output(argv):
        if argv[0] == 'rev-parse': return 'revision'
        if argv[:2] == ['docker', 'top']: return 'PID\n123\n'
        if argv[0] == 'ss':
            return f'LISTEN 0 128 {address[0]}:{address[1]} 0.0.0.0:* users:(("node",pid=123,fd=3))'
        if argv[:2] == ['docker', 'run']:
            return json.dumps({'release': {'commit': 'revision'}, 'hashes': {},
                               'rust_executable': True, 'legacy_telegram': False})
        raise AssertionError(argv)
    monkeypatch.setattr(release, 'output', output)
    class Response:
        status = 200
        def __init__(self, value): self.value = value
        def read(self): return json.dumps(self.value).encode() if self.value is not None else b''
    def request(self, method, path, body=None, headers=None):
        route = path.removeprefix('/v1.55/')
        state['operations'].append((method, route))
        if route.startswith('images/'):
            result = {'Id': 'old-image' if 'old-tag' in route else 'new-image'}
        elif route.startswith('containers/userio-frontend') or route.startswith('containers/userio-voice'):
            result = other
        elif route == 'containers/userio-backend/json':
            result = state['container']
        elif route.startswith('containers/userio-backend/stop'):
            state['container']['State']['Running'] = False
            if not busy: holder.close()
            result = None
        elif route == 'containers/userio-backend' and method == 'DELETE':
            state['container'] = None
            result = None
        elif route.startswith('containers/create'):
            cfg = json.loads(body)
            state['container'] = {'Id': 'new-id', 'Image': 'new-image',
                'State': {'Running': False}, 'HostConfig': cfg.pop('HostConfig'),
                'Config': cfg, 'Mounts': [{'Destination': '/var/lib/universal-userio', 'RW': True}]}
            result = {'Id': 'new-id'}
        elif route.endswith('/start'):
            state['container']['State']['Running'] = True
            result = None
        else: raise AssertionError((method, route))
        self.fixture_response = Response(result)
    monkeypatch.setattr(http.client.HTTPConnection, 'request', request)
    monkeypatch.setattr(http.client.HTTPConnection, 'getresponse', lambda self: self.fixture_response)
    monkeypatch.setattr(http.client.HTTPConnection, 'close', lambda self: None)
    class Accounts:
        def __enter__(self): return self
        def __exit__(self, *args): pass
        def read(self): return b'{"accounts":[{"id":"one"}]}'
    monkeypatch.setattr(urllib.request, 'urlopen', lambda *a, **k: Accounts())
    def run(*args, **kwargs):
        state['health_calls'] += 1
        return SimpleNamespace(returncode=0 if rollback_healthy or state['health_calls'] == 1 else 1)
    monkeypatch.setattr(subprocess, 'run', run)
    monkeypatch.setattr(release.time, 'sleep', lambda _: None)
    clock = iter(range(0, 10000, 31))
    monkeypatch.setattr(release.time, 'monotonic', lambda: next(clock))
    return release, state, holder, config, original


def test_replacement_busy_listener_restores_old_without_deleting_or_creating(tmp_path, monkeypatch):
    release, state, holder, config, original = _replacement_fixture(tmp_path, monkeypatch, busy=True)
    try:
        failure = None
        try:
            release._replace_backend_locked(image='new', revision='revision', expected_container='old-id',
                                            receipt_directory=tmp_path / 'receipt')
        except RuntimeError as error:
            failure = error
        destructive = [(m, r) for m, r in state['operations']
                       if m == 'DELETE' or r.startswith('containers/create')]
        assert destructive == []
        assert failure is not None and 'listener' in str(failure)
        assert state['container']['Id'] == 'old-id'
        assert state['container']['State']['Running']
        assert ('POST', 'containers/userio-backend/start') in state['operations']
        assert (config / 'compose.host.json').read_bytes() == original
        assert json.loads((tmp_path / 'receipt/receipt.json').read_text())['status'] == 'rolled_back'
    finally:
        holder.close()


def test_replacement_busy_listener_does_not_claim_healthy_failed_rollback(tmp_path, monkeypatch):
    import pytest
    release, state, holder, _, _ = _replacement_fixture(tmp_path, monkeypatch, busy=True, rollback_healthy=False)
    try:
        with pytest.raises(RuntimeError, match='supervisor readiness failed'):
            release._replace_backend_locked(image='new', revision='revision', expected_container='old-id',
                                            receipt_directory=tmp_path / 'receipt')
        assert ('POST', 'containers/userio-backend/start') in state['operations']
        assert not (tmp_path / 'receipt/receipt.json').exists()
    finally:
        holder.close()


def test_replacement_after_listener_released_installs_candidate(tmp_path, monkeypatch):
    release, state, holder, _, _ = _replacement_fixture(tmp_path, monkeypatch, busy=False)
    try:
        release._replace_backend_locked(image='new', revision='revision', expected_container='old-id',
                                        receipt_directory=tmp_path / 'receipt')
        assert state['container']['Id'] == 'new-id'
        assert state['container']['State']['Running']
        assert json.loads((tmp_path / 'receipt/receipt.json').read_text())['status'] == 'installed'
    finally:
        holder.close()


def test_failed_candidate_persists_bind_observation_after_removal(tmp_path, monkeypatch):
    import pytest
    import subprocess
    from types import SimpleNamespace
    release, state, holder, _, _ = _replacement_fixture(tmp_path, monkeypatch, busy=False)
    event = json.dumps({'event': 'userio_whatsapp_bind_failure', 'port': 18096,
                        'timestamp': '2026-12-15T14:55:00.000Z'})
    health = 0
    def run(argv, **kwargs):
        nonlocal health
        if argv[:2] == ['docker', 'logs']:
            return SimpleNamespace(stdout=event, stderr='', returncode=0)
        if argv[0] == 'ss':
            return SimpleNamespace(stdout='', stderr='', returncode=0)
        health += 1
        return SimpleNamespace(returncode=1 if 2 <= health <= 31 else 0)
    monkeypatch.setattr(subprocess, 'run', run)
    try:
        with pytest.raises(RuntimeError, match='backend supervisor readiness failed'):
            release._replace_backend_locked(image='new', revision='revision', expected_container='old-id',
                                            receipt_directory=tmp_path / 'receipt')
        assert ('DELETE', 'containers/userio-backend') in state['operations']
        evidence = json.loads((tmp_path / 'receipt/whatsapp-bind-observation.json').read_text())
        assert evidence['phase'] == 'later_host_sample' and evidence['owner'] == 'unknown'
        assert evidence['bind_timestamp'] == '2026-12-15T14:55:00.000Z'
    finally:
        holder.close()


def test_final_capture_uses_exact_candidate_and_preserves_failure(tmp_path, monkeypatch):
    import pytest
    import subprocess
    from types import SimpleNamespace
    release, state, holder, _, _ = _replacement_fixture(tmp_path, monkeypatch, busy=False)
    seen = []
    health_calls = 0
    def run(argv, **kwargs):
        nonlocal health_calls
        if argv[:2] == ['docker', 'logs']:
            seen.append(argv[-1])
            assert ('DELETE', 'containers/userio-backend') in state['operations']
            return SimpleNamespace(stdout=json.dumps({'event':'userio_whatsapp_bind_failure','port':18096,'timestamp':'2026-12-15T14:55:00.000Z'}), stderr='', returncode=0)
        if argv[0] == 'ss':
            return SimpleNamespace(stdout='', stderr='', returncode=0)
        health_calls += 1
        return SimpleNamespace(stdout='', stderr='', returncode=0 if health_calls == 1 or health_calls > 31 else 1)
    monkeypatch.setattr(subprocess, 'run', run)
    try:
        with pytest.raises(RuntimeError):
            release._replace_backend_locked(image='new', revision='revision', expected_container='old-id',
                                            receipt_directory=tmp_path / 'receipt')
        assert seen == ['new-id']
        assert (tmp_path / 'receipt/whatsapp-bind-observation.json').exists()
    finally:
        holder.close()


def _voice_archive_fixture(tmp_path, monkeypatch):
    module = _load_release_module()
    archive_root = tmp_path / 'backups' / 'universal-userio'
    archive_root.mkdir(parents=True)
    config_root = tmp_path / 'etc' / 'userio-containers'
    config_root.mkdir(parents=True)
    for name in module.VOICE_CONFIG_FILES:
        (config_root / name).write_text(json.dumps({'mode': 'host-replaced', 'api_key': 'host-secret'}))
    secretary_config = tmp_path / 'etc' / 'agentcall-secretary-voice.json'
    secretary_config.write_text(json.dumps({'model': 'host-replaced', 'token': 'host-secret'}))
    identity_map = tmp_path / 'etc' / 'agentcall-secretary-identities.json'
    identity_map.write_text(json.dumps({'matrix:test': 'host-replaced'}))
    bridge_root = tmp_path / 'usr' / 'local' / 'lib' / 'agentcall'
    bridge_root.mkdir(parents=True)
    (bridge_root / 'agentcall_realtime_bridge.py').symlink_to(
        '/opt/universal-userio/src/universal_userio/voice/agentcall_realtime_bridge.py')
    sdk_root = tmp_path / 'opt' / 'exmanager-voice' / '1db611b'
    sdk_file = sdk_root / 'integrations' / 'agentcall' / 'agentcall_secretary_voice.py'
    sdk_file.parent.mkdir(parents=True)
    sdk_file.write_text('host replacement SDK\n')
    config_mount = {'Source': str(config_root), 'Destination': '/etc/userio-containers'}
    mounts = [
        config_mount,
        {'Source': str(bridge_root), 'Destination': '/usr/local/lib/agentcall'},
        {'Source': str(sdk_root), 'Destination': '/opt/exmanager-voice/b57ae06'},
        {'Source': str(secretary_config), 'Destination': '/etc/agentcall-secretary-voice.json'},
        {'Source': str(identity_map), 'Destination': '/etc/agentcall-secretary-identities.json'},
    ]
    proc_root = tmp_path / 'proc'
    container_root = tmp_path / 'consumer-root'
    proc_pid_root = proc_root / '321'
    proc_pid_root.mkdir(parents=True)
    container_root.mkdir()
    (proc_pid_root / 'root').symlink_to(container_root, target_is_directory=True)
    consumer_root = proc_pid_root / 'root'
    for mount in mounts:
        destination = Path(mount['Destination'])
        mounted_path = consumer_root / str(destination).lstrip('/')
        source_path = Path(mount['Source'])
        if source_path.is_dir():
            mounted_path.mkdir(parents=True, exist_ok=True)
            for child in source_path.rglob('*'):
                relative = child.relative_to(source_path)
                target = mounted_path / relative
                if child.is_dir():
                    target.mkdir(parents=True, exist_ok=True)
                elif child.is_symlink():
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.symlink_to(os.readlink(child))
                elif child.is_file():
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_bytes(child.read_bytes())
        else:
            mounted_path.parent.mkdir(parents=True, exist_ok=True)
            mounted_path.write_bytes(source_path.read_bytes())
    for name in module.VOICE_CONFIG_FILES:
        (consumer_root / 'etc' / 'userio-containers' / name).write_text(
            json.dumps({'mode': 'mounted-old-inode', 'api_key': 'mounted-secret'}))
    (consumer_root / 'etc' / 'agentcall-secretary-voice.json').write_text(
        json.dumps({'model': 'mounted-old-inode', 'token': 'mounted-secret'}))
    (consumer_root / 'etc' / 'agentcall-secretary-identities.json').write_text(
        json.dumps({'matrix:test': 'mounted-old-inode'}))
    bridge_link = consumer_root / 'usr' / 'local' / 'lib' / 'agentcall' / 'agentcall_realtime_bridge.py'
    bridge_link.unlink()
    bridge_target_path = '/opt/universal-userio/src/universal_userio/voice/agentcall_realtime_bridge.py'
    bridge_link.symlink_to(bridge_target_path)
    mounted_bridge_target = consumer_root / bridge_target_path.lstrip('/')
    mounted_bridge_target.parent.mkdir(parents=True, exist_ok=True)
    mounted_bridge_target.write_text('mounted old bridge target inode\n')
    mounted_sdk_file = consumer_root / 'opt' / 'exmanager-voice' / 'b57ae06' / 'integrations' / 'agentcall' / 'agentcall_secretary_voice.py'
    mounted_sdk_file.parent.mkdir(parents=True, exist_ok=True)
    mounted_sdk_file.write_text('mounted old SDK inode\n')
    current = {
        'Id': 'container-live-id', 'Name': '/userio-voice', 'Image': 'sha256:current-image',
        'State': {'Running': True, 'Status': 'running', 'Pid': 321},
        'Config': {'Image': 'ghcr.io/megamen32/universal-userio-voice:sha-f199406',
                   'Env': ['SAFE_MODE=1', 'OMNIROUTE_API_KEY=private-sentinel'],
                   'Labels': {'org.opencontainers.image.revision': 'f199406f8b43dcfd1a2797d04d235bee6b466f66'}},
        'HostConfig': {'NetworkMode': 'host', 'RestartPolicy': {'Name': 'unless-stopped'}},
        'Mounts': mounts, 'NetworkSettings': {'Networks': {'host': {}}},
    }
    old = {
        'Id': 'container-rollback-id', 'Name': '/userio-voice-prev-speech-test', 'Image': 'sha256:old-image',
        'State': {'Running': False, 'Status': 'exited'},
        'Config': {'Image': 'ghcr.io/megamen32/universal-userio-voice@sha256:old'},
        'HostConfig': {'NetworkMode': 'host'}, 'Mounts': [],
    }
    images = {
        'sha256:current-image': {'Id': 'sha256:current-image', 'RepoDigests':
            ['ghcr.io/megamen32/universal-userio-voice@sha256:current'],
            'Config': {'Labels': {'org.opencontainers.image.revision': 'f199406f8b43dcfd1a2797d04d235bee6b466f66'}}},
        'sha256:old-image': {'Id': 'sha256:old-image', 'RepoDigests':
            ['ghcr.io/megamen32/universal-userio-voice@sha256:old'], 'Config': {'Labels': {}}},
    }
    calls = []

    def fake_docker(args, description):
        calls.append(tuple(args))
        if args[0] == 'image':
            image = images[args[-1]]
            return json.dumps([image]).encode(), [image]
        identifier = args[-1]
        row = current if identifier == module.VOICE_CONTAINER else old
        return json.dumps([row]).encode(), [row]

    def fake_docker_text(args, description):
        calls.append(tuple(args))
        assert args[0] == 'ps'
        return b'container-rollback-id\n'

    monkeypatch.setattr(module, '_archive_docker_json', fake_docker)
    monkeypatch.setattr(module, '_archive_docker_text', fake_docker_text)
    monkeypatch.setattr(module, 'VOICE_ARCHIVE_ROOT', archive_root)
    monkeypatch.setattr(module, 'VOICE_PROC_ROOT', proc_root, raising=False)
    monkeypatch.setattr(module, '_archive_process_identity', lambda row: {
        'pid': row['State']['Pid'], 'start_time': 10, 'mount_namespace_inode': 99}, raising=False)
    lock_path = tmp_path / 'run' / 'lock' / 'voice.lock'
    lock_path.parent.mkdir(parents=True)
    monkeypatch.setattr(module, 'VOICE_ARCHIVE_LOCK', lock_path)
    monkeypatch.setattr(module, 'CONFIG', config_root)
    monkeypatch.setattr(module.os, 'geteuid', lambda: 0)
    monkeypatch.setattr(module.os, 'fchown', lambda *_: None)
    monkeypatch.setattr(module.os, 'chown', lambda *_: None)
    monkeypatch.setattr(module, '_archive_root_is_safe', lambda _: True)
    monkeypatch.setattr(module, '_archive_has_owner_mode',
                        lambda path, mode: stat.S_IMODE(path.stat().st_mode) == mode)
    return module, archive_root, current, old, images, calls, consumer_root


def test_archive_voice_writes_secret_bearing_snapshot_root_only_without_runtime_mutation(tmp_path, monkeypatch):
    module, archive_root, _, _, _, calls, consumer_root = _voice_archive_fixture(tmp_path, monkeypatch)
    target = archive_root / 'voice-20261023-test'

    receipt = module.archive_voice(target)

    assert receipt['status'] == 'archived_only'
    assert receipt['no_runtime_changes'] is True
    assert receipt['image_digest'].endswith('@sha256:current')
    assert receipt['source_revision'] == 'f199406f8b43dcfd1a2797d04d235bee6b466f66'
    assert receipt['rollback_container_ids'] == ['container-rollback-id']
    assert stat.S_IMODE(target.stat().st_mode) == 0o700
    assert all(stat.S_IMODE(path.stat().st_mode) == 0o600 for path in target.rglob('*') if path.is_file())
    manifest_bytes = (target / 'manifest.json').read_bytes()
    assert b'private-sentinel' not in manifest_bytes
    assert b'private-sentinel' in (target / 'container-inspect.json').read_bytes()
    archived_voice_config = (target / 'config' / 'userio-containers--voice.json').read_bytes()
    assert archived_voice_config == (consumer_root / 'etc' / 'userio-containers' / 'voice.json').read_bytes()
    assert b'mounted-old-inode' in archived_voice_config
    manifest = json.loads(manifest_bytes)
    expected_bridge = consumer_root / 'opt' / 'universal-userio' / 'src' / 'universal_userio' / 'voice' / 'agentcall_realtime_bridge.py'
    expected_sdk = consumer_root / 'opt' / 'exmanager-voice' / 'b57ae06' / 'integrations' / 'agentcall' / 'agentcall_secretary_voice.py'
    assert manifest['bridge']['sha256'] == hashlib.sha256(expected_bridge.read_bytes()).hexdigest()
    assert manifest['secretary_sdk']['entrypoint_sha256'] == hashlib.sha256(expected_sdk.read_bytes()).hexdigest()
    assert manifest['bridge']['symlinks'] == [{'path': '/usr/local/lib/agentcall/agentcall_realtime_bridge.py',
                                                'target': '/opt/universal-userio/src/universal_userio/voice/agentcall_realtime_bridge.py'}]
    host_sdk = tmp_path / 'opt' / 'exmanager-voice' / '1db611b' / 'integrations' / 'agentcall' / 'agentcall_secretary_voice.py'
    assert manifest['secretary_sdk']['entrypoint_sha256'] != hashlib.sha256(host_sdk.read_bytes()).hexdigest()
    for row in (target / 'SHA256SUMS').read_text().splitlines():
        digest, name = row.split('  ', 1)
        assert hashlib.sha256((target / name).read_bytes()).hexdigest() == digest
    assert all(args[0] in {'inspect', 'image', 'ps'} for args in calls)


def test_archive_voice_keeps_container_symlink_target_when_host_mount_entry_is_atomically_replaced(tmp_path, monkeypatch):
    module, archive_root, _, _, _, _, consumer_root = _voice_archive_fixture(tmp_path, monkeypatch)
    host_entry = tmp_path / 'usr' / 'local' / 'lib' / 'agentcall' / 'agentcall_realtime_bridge.py'
    replacement = host_entry.with_name('bridge.new')
    replacement.write_text('host atomically replaced bridge\n')
    replacement.replace(host_entry)

    target = archive_root / 'voice-container-symlink-view'
    receipt = module.archive_voice(target)
    manifest = json.loads((target / 'manifest.json').read_bytes())
    consumer_target = consumer_root / 'opt' / 'universal-userio' / 'src' / 'universal_userio' / 'voice' / 'agentcall_realtime_bridge.py'

    assert manifest['bridge']['sha256'] == hashlib.sha256(consumer_target.read_bytes()).hexdigest()
    assert manifest['bridge']['sha256'] != hashlib.sha256(host_entry.read_bytes()).hexdigest()
    assert manifest['bridge']['resolved_container_path'] == '/opt/universal-userio/src/universal_userio/voice/agentcall_realtime_bridge.py'
    assert manifest['bridge']['symlinks'][0]['target'] == manifest['bridge']['resolved_container_path']
    assert receipt['bridge_sha256'] == manifest['bridge']['sha256']


def test_archive_container_reader_rejects_symlink_escape_and_broken_target(tmp_path, monkeypatch):
    module, _, _, _, _, _, consumer_root = _voice_archive_fixture(tmp_path, monkeypatch)
    bridge = consumer_root / 'usr' / 'local' / 'lib' / 'agentcall' / 'agentcall_realtime_bridge.py'
    identity = {'pid': 321}

    bridge.unlink()
    bridge.symlink_to('/../../etc/passwd')
    try:
        module._archive_read_container_file(identity, '/usr/local/lib/agentcall/agentcall_realtime_bridge.py')
    except RuntimeError as error:
        assert str(error) == 'container symlink escapes its root'
    else:
        raise AssertionError('symlink with parent traversal must be rejected')

    bridge.unlink()
    bridge.symlink_to('/opt/universal-userio/missing/bridge.py')
    try:
        module._archive_read_container_file(identity, '/usr/local/lib/agentcall/agentcall_realtime_bridge.py')
    except RuntimeError as error:
        assert str(error) == 'container mounted file is unavailable'
    else:
        raise AssertionError('broken symlink must be rejected')


def test_archive_voice_rejects_bridge_symlink_mutated_during_capture(tmp_path, monkeypatch):
    module, archive_root, _, _, _, _, consumer_root = _voice_archive_fixture(tmp_path, monkeypatch)
    bridge = consumer_root / 'usr' / 'local' / 'lib' / 'agentcall' / 'agentcall_realtime_bridge.py'
    alternate = consumer_root / 'opt' / 'universal-userio' / 'alternate' / 'bridge.py'
    alternate.parent.mkdir(parents=True)
    alternate.write_text('different live target\n')
    original = module._archive_docker_json
    reads = 0

    def mutate_link_before_final_inspect(args, description):
        nonlocal reads
        if args[0] == 'inspect' and args[-1] == module.VOICE_CONTAINER:
            reads += 1
            if reads == 2:
                bridge.unlink()
                bridge.symlink_to('/opt/universal-userio/alternate/bridge.py')
        return original(args, description)

    monkeypatch.setattr(module, '_archive_docker_json', mutate_link_before_final_inspect)
    target = archive_root / 'voice-symlink-drift'
    try:
        module.archive_voice(target)
    except RuntimeError as error:
        assert str(error) == 'mounted AgentCall bridge changed during archive capture'
    else:
        raise AssertionError('archive must reject a changed bridge symlink/target')
    assert not target.exists()
    assert not list(archive_root.glob('.voice-archive-*'))


def test_archive_voice_accepts_permuted_but_identical_docker_mount_records(tmp_path, monkeypatch):
    module, archive_root, current, _, _, _, _ = _voice_archive_fixture(tmp_path, monkeypatch)
    original = module._archive_docker_json
    inspect_reads = 0

    def permute_mounts_on_final_inspect(args, description):
        nonlocal inspect_reads
        if args[0] == 'inspect' and args[-1] == module.VOICE_CONTAINER:
            inspect_reads += 1
            row = copy.deepcopy(current)
            if inspect_reads == 2:
                row['Mounts'] = list(reversed(row['Mounts']))
            return json.dumps([row]).encode(), [row]
        return original(args, description)

    monkeypatch.setattr(module, '_archive_docker_json', permute_mounts_on_final_inspect)
    receipt = module.archive_voice(archive_root / 'voice-mount-order-stable')
    assert receipt['status'] == 'archived_only'


def test_archive_voice_rejects_changed_full_mount_record(tmp_path, monkeypatch):
    module, archive_root, current, _, _, _, _ = _voice_archive_fixture(tmp_path, monkeypatch)
    original = module._archive_docker_json
    inspect_reads = 0

    def change_mount_record_on_final_inspect(args, description):
        nonlocal inspect_reads
        if args[0] == 'inspect' and args[-1] == module.VOICE_CONTAINER:
            inspect_reads += 1
            row = copy.deepcopy(current)
            if inspect_reads == 2:
                row['Mounts'][0]['Propagation'] = 'changed'
            return json.dumps([row]).encode(), [row]
        return original(args, description)

    monkeypatch.setattr(module, '_archive_docker_json', change_mount_record_on_final_inspect)
    target = archive_root / 'voice-mount-content-drift'
    try:
        module.archive_voice(target)
    except RuntimeError as error:
        assert str(error) == 'live Voice container changed during archive capture'
    else:
        raise AssertionError('archive must reject changed full mount metadata')
    assert not target.exists()
    assert not list(archive_root.glob('.voice-archive-*'))


def test_archive_voice_fails_closed_without_immutable_image_digest(tmp_path, monkeypatch):
    module, archive_root, _, _, images, _, _ = _voice_archive_fixture(tmp_path, monkeypatch)
    images['sha256:current-image']['RepoDigests'] = []

    try:
        module.archive_voice(archive_root / 'voice-no-digest')
    except RuntimeError as error:
        assert str(error) == 'live voice image has no immutable registry digest'
    else:
        raise AssertionError('archive should reject a mutable/unpublished image')
    assert not (archive_root / 'voice-no-digest').exists()
    assert not list(archive_root.glob('.voice-archive-*'))


def test_archive_voice_fails_closed_when_running_container_is_missing(tmp_path, monkeypatch):
    module, archive_root, current, _, _, _, _ = _voice_archive_fixture(tmp_path, monkeypatch)
    current['State']['Running'] = False

    try:
        module.archive_voice(archive_root / 'voice-not-running')
    except RuntimeError as error:
        assert str(error) == 'canonical userio-voice container is not running'
    else:
        raise AssertionError('archive should reject a stopped runtime')
    assert not (archive_root / 'voice-not-running').exists()


def test_archive_voice_fails_closed_without_rollback_container(tmp_path, monkeypatch):
    module, archive_root, _, _, _, _, _ = _voice_archive_fixture(tmp_path, monkeypatch)
    original = module._archive_docker_text

    def without_rollback(args, description):
        if args[0] == 'ps':
            return b''
        return original(args, description)

    monkeypatch.setattr(module, '_archive_docker_text', without_rollback)
    try:
        module.archive_voice(archive_root / 'voice-no-rollback')
    except RuntimeError as error:
        assert str(error) == 'no retained previous userio-voice container is available for rollback'
    else:
        raise AssertionError('archive should require a retained rollback container')
    assert not (archive_root / 'voice-no-rollback').exists()


def test_archive_voice_rejects_non_root_before_reading_runtime(tmp_path, monkeypatch):
    module, archive_root, _, _, _, calls, _ = _voice_archive_fixture(tmp_path, monkeypatch)
    monkeypatch.setattr(module.os, 'geteuid', lambda: 1000)
    try:
        module.archive_voice(archive_root / 'voice-unprivileged')
    except RuntimeError as error:
        assert str(error) == 'archive-voice requires root'
    else:
        raise AssertionError('archive should require effective root')
    assert calls == []
    assert not (archive_root / 'voice-unprivileged').exists()


def test_archive_voice_owner_mode_guard_requires_root_owned_exact_modes():
    module = _load_release_module()

    class FakeStatPath:
        def __init__(self, uid, gid, mode):
            self.value = type('Stat', (), {'st_uid': uid, 'st_gid': gid, 'st_mode': stat.S_IFREG | mode})()

        def stat(self):
            return self.value

    assert module._archive_has_owner_mode(FakeStatPath(0, 0, 0o600), 0o600)
    assert module._archive_has_owner_mode(FakeStatPath(0, 0, stat.S_IFDIR | 0o700), 0o700)
    assert not module._archive_has_owner_mode(FakeStatPath(1000, 0, 0o600), 0o600)
    assert not module._archive_has_owner_mode(FakeStatPath(0, 1000, 0o600), 0o600)
    assert not module._archive_has_owner_mode(FakeStatPath(0, 0, 0o644), 0o600)
    assert not module._archive_has_owner_mode(FakeStatPath(0, 0, stat.S_IFDIR | 0o755), 0o700)


def test_archive_voice_does_not_touch_an_existing_destination(tmp_path, monkeypatch):
    module, archive_root, _, _, _, calls, _ = _voice_archive_fixture(tmp_path, monkeypatch)
    target = archive_root / 'voice-existing'
    target.mkdir(mode=0o700)
    sentinel = target / 'owner-file'
    sentinel.write_text('preserve')

    try:
        module.archive_voice(target)
    except RuntimeError as error:
        assert str(error) == 'archive directory already exists; reconcile before retrying'
    else:
        raise AssertionError('archive must not overwrite an existing destination')
    assert sentinel.read_text() == 'preserve'
    assert calls == []


def test_archive_voice_atomic_publish_does_not_replace_racing_destination(tmp_path, monkeypatch):
    module, archive_root, _, _, _, _, _ = _voice_archive_fixture(tmp_path, monkeypatch)
    target = archive_root / 'voice-race'
    original = module._archive_rename_noreplace

    def create_competing_target(source, destination):
        destination.mkdir(mode=0o700)
        (destination / 'owner-file').write_text('preserve')
        return original(source, destination)

    monkeypatch.setattr(module, '_archive_rename_noreplace', create_competing_target)
    try:
        module.archive_voice(target)
    except RuntimeError as error:
        assert str(error) == 'archive destination already exists; reconcile before retrying'
    else:
        raise AssertionError('atomic publication must not overwrite a racing destination')
    assert (target / 'owner-file').read_text() == 'preserve'
    assert not list(archive_root.glob('.voice-archive-*'))


def test_archive_voice_fails_closed_on_snapshot_readback_checksum_mismatch(tmp_path, monkeypatch):
    module, archive_root, _, _, _, _, _ = _voice_archive_fixture(tmp_path, monkeypatch)
    monkeypatch.setattr(module, '_archive_verify_file', lambda *_: False)

    try:
        module.archive_voice(archive_root / 'voice-bad-readback')
    except RuntimeError as error:
        assert str(error) == 'archive snapshot readback hash mismatch'
    else:
        raise AssertionError('archive must reject a checksum mismatch')
    assert not (archive_root / 'voice-bad-readback').exists()
    assert not list(archive_root.glob('.voice-archive-*'))


def test_archive_voice_rejects_running_rollback_container(tmp_path, monkeypatch):
    module, archive_root, _, old, _, _, _ = _voice_archive_fixture(tmp_path, monkeypatch)
    old['State']['Running'] = True

    try:
        module.archive_voice(archive_root / 'voice-running-rollback')
    except RuntimeError as error:
        assert str(error) == 'previous userio-voice rollback container is unexpectedly running'
    else:
        raise AssertionError('archive must reject an active rollback container')
    assert not (archive_root / 'voice-running-rollback').exists()


def test_archive_voice_rejects_container_process_identity_drift(tmp_path, monkeypatch):
    module, archive_root, current, _, _, _, _ = _voice_archive_fixture(tmp_path, monkeypatch)
    original = module._archive_docker_json
    reads = 0

    def restart_before_final_inspect(args, description):
        nonlocal reads
        if args[0] == 'inspect' and args[-1] == module.VOICE_CONTAINER:
            reads += 1
            if reads == 2:
                current['State']['Pid'] = 322
        return original(args, description)

    monkeypatch.setattr(module, '_archive_docker_json', restart_before_final_inspect)
    try:
        module.archive_voice(archive_root / 'voice-process-drift')
    except RuntimeError as error:
        assert str(error) == 'live Voice container changed during archive capture'
    else:
        raise AssertionError('archive must reject a changed container init process')
    assert not (archive_root / 'voice-process-drift').exists()
    assert not list(archive_root.glob('.voice-archive-*'))


def test_archive_voice_rejects_mounted_config_drift_during_capture(tmp_path, monkeypatch):
    module, archive_root, _, _, _, _, consumer_root = _voice_archive_fixture(tmp_path, monkeypatch)
    original = module._archive_docker_json
    reads = 0

    def replace_consumer_config_before_final_inspect(args, description):
        nonlocal reads
        if args[0] == 'inspect' and args[-1] == module.VOICE_CONTAINER:
            reads += 1
            if reads == 2:
                (consumer_root / 'etc' / 'userio-containers' / 'voice.json').write_text(
                    json.dumps({'mode': 'changed-mid-snapshot'}))
        return original(args, description)

    monkeypatch.setattr(module, '_archive_docker_json', replace_consumer_config_before_final_inspect)
    try:
        module.archive_voice(archive_root / 'voice-config-drift')
    except RuntimeError as error:
        assert str(error) == 'mounted Voice config changed during archive capture'
    else:
        raise AssertionError('archive must reject a changing mounted config')
    assert not (archive_root / 'voice-config-drift').exists()
    assert not list(archive_root.glob('.voice-archive-*'))

def test_unsupported_dry_run_never_invokes_backend_replacement(monkeypatch):
    import sys
    import pytest
    release = _load_release_module()
    called = []
    monkeypatch.setattr(release, 'replace_backend', lambda **kwargs: called.append(kwargs))
    monkeypatch.setattr(sys, 'argv', ['container_release.py', 'replace-backend', '--dry-run', '--image', 'candidate', '--revision', 'revision', '--expected-container', 'old', '--receipt-directory', '/tmp/unused'])
    with pytest.raises(SystemExit) as error:
        release.main()
    assert error.value.code == 2
    assert called == []
def test_backend_stop_allows_tcp_time_wait_to_expire():
    import inspect
    release = _load_release_module()
    assert inspect.signature(release._stop_backend_for_replacement).parameters['timeout'].default >= 75

def test_history_page_hash_is_bound_to_candidate_and_historical_revision(monkeypatch):
    release = _load_release_module()
    source = "connectors/telegram-grammers/src/history_page.rs"
    assert source in release.BACKEND_SOURCE_HASH_PATHS
    assert release.backend_source_target(source) == "/opt/userio-telegram-grammers/src/history_page.rs"

    calls = []
    def ls_tree(args):
        calls.append(args)
        assert "ls-tree" in args
        return source if "new-pin" in args else ""

    monkeypatch.setattr(release, "output", ls_tree)
    core = "src/universal_userio/connector_live_history.py"
    assert core in release.BACKEND_SOURCE_HASH_PATHS
    assert {source, core} <= set(release.backend_recovery_hash_paths("new-pin", {}))
    assert not {source, core}.intersection(release.backend_recovery_hash_paths("old-pin", {}))
    # The new file is included for a new immutable revision even if the
    # recorded receipt omits it; the controller's exact hash comparison fails.
    assert "connectors/telegram-grammers/src/server.rs" in release.backend_recovery_hash_paths("old-pin", {})
    assert len(calls) == 3

def test_contact_sources_hash_only_for_revisions_with_registered_resolver(monkeypatch):
    release = _load_release_module()
    history = "connectors/telegram-grammers/src/history_page.rs"
    contact = "connectors/telegram-grammers/src/contact_resolve.rs"
    registry = "src/universal_userio/connector_contract.py"
    assert {history, contact, registry} <= set(release.BACKEND_SOURCE_HASH_PATHS)

    def ls_tree(args):
        if "contact-pin" in args:
            return history + "\n" + contact
        return history if "history-pin" in args else ""

    monkeypatch.setattr(release, "output", ls_tree)
    assert {history, contact, registry} <= set(release.backend_recovery_hash_paths("contact-pin", {}))
    prior = release.backend_recovery_hash_paths("history-pin", {})
    assert history in prior and contact not in prior and registry not in prior
    assert not {history, contact, registry}.intersection(release.backend_recovery_hash_paths("old-pin", {}))


def test_provider_watchdog_source_hash_is_revision_bound(monkeypatch):
    release = _load_release_module()
    watchdog = "connectors/telegram-grammers/src/watchdog.rs"
    history = "connectors/telegram-grammers/src/history_page.rs"
    contact = "connectors/telegram-grammers/src/contact_resolve.rs"
    assert watchdog in release.BACKEND_SOURCE_HASH_PATHS
    assert release.backend_source_target(watchdog) == "/opt/userio-telegram-grammers/src/watchdog.rs"

    def ls_tree(args):
        assert "ls-tree" in args
        return "\n".join([history, contact] + ([watchdog] if "watchdog-pin" in args else []))

    monkeypatch.setattr(release, "output", ls_tree)
    assert watchdog in release.backend_recovery_hash_paths("watchdog-pin", {})
    assert watchdog not in release.backend_recovery_hash_paths("old-pin", {})
    assert {history, contact} <= set(release.backend_recovery_hash_paths("old-pin", {}))


def test_native_typing_and_read_ack_hashes_are_revision_bound(monkeypatch):
    release = _load_release_module()
    typing = "connectors/telegram-grammers/src/typing.rs"
    read_ack = "connectors/telegram-grammers/src/read_ack.rs"
    existing = ["connectors/telegram-grammers/src/history_page.rs",
                "connectors/telegram-grammers/src/contact_resolve.rs",
                "connectors/telegram-grammers/src/watchdog.rs"]
    assert {typing, read_ack} <= set(release.BACKEND_SOURCE_HASH_PATHS)
    assert release.backend_source_target(typing) == "/opt/userio-telegram-grammers/src/typing.rs"
    assert release.backend_source_target(read_ack) == "/opt/userio-telegram-grammers/src/read_ack.rs"

    def ls_tree(args):
        assert "ls-tree" in args
        seen = existing + ([typing] if "typing-pin" in args or "read-pin" in args else [])
        return "\n".join(seen + ([read_ack] if "read-pin" in args else []))

    monkeypatch.setattr(release, "output", ls_tree)
    assert {typing, read_ack} <= set(release.backend_recovery_hash_paths("read-pin", {}))
    earlier = release.backend_recovery_hash_paths("typing-pin", {})
    assert typing in earlier and read_ack not in earlier
    old = release.backend_recovery_hash_paths("old-pin", {})
    assert not {typing, read_ack}.intersection(old)
