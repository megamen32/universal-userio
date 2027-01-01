"""External release readiness contract with synthetic Docker and clock."""
import json
from pathlib import Path

from test_container_release_revision import _load_release_module, _replacement_fixture


def test_replacement_waits_for_configured_slow_supervisor(tmp_path, monkeypatch):
    import pytest
    import subprocess
    from types import SimpleNamespace
    for configured, ready_after in [(None, 75), (420, 350)]:
        area = tmp_path / str(ready_after)
        area.mkdir()
        release, state, holder, config, _ = _replacement_fixture(area, monkeypatch, busy=False)
        try:
            if configured is not None:
                path = config / 'processes.json'
                spec = json.loads(path.read_text())
                spec['readiness_timeout_seconds'] = configured
                path.write_text(json.dumps(spec))
            clock = [0.]
            monkeypatch.setattr(release.time, 'monotonic', lambda: clock[0])
            monkeypatch.setattr(release.time, 'sleep', lambda seconds: clock.__setitem__(0, clock[0] + seconds))
            candidate_start = []
            def run(argv, **kwargs):
                if argv[:2] in (['docker', 'logs'], ['ss']):
                    return SimpleNamespace(stdout='', stderr='', returncode=0)
                if state['container']['Config']['Image'] != 'new':
                    return SimpleNamespace(returncode=0)
                if not candidate_start:
                    candidate_start.append(clock[0])
                return SimpleNamespace(returncode=int(clock[0] - candidate_start[0] < ready_after))
            monkeypatch.setattr(subprocess, 'run', run)
            release._replace_backend_locked(image='new', revision='revision', expected_container='old-id',
                                            receipt_directory=area / 'receipt')
            assert clock[0] - candidate_start[0] >= ready_after
            assert json.loads((area / 'receipt/receipt.json').read_text())['status'] == 'installed'
            assert state['container']['Config']['Image'] == 'new'
        finally:
            holder.close()
            monkeypatch.undo()


def test_replacement_invalid_readiness_setting_refuses_before_mutation(tmp_path, monkeypatch):
    import pytest
    release, state, holder, config, _ = _replacement_fixture(tmp_path, monkeypatch, busy=False)
    try:
        path = config / 'processes.json'
        spec = json.loads(path.read_text())
        spec['readiness_timeout_seconds'] = True
        path.write_text(json.dumps(spec))
        with pytest.raises(ValueError, match='readiness_timeout_seconds'):
            release._replace_backend_locked(image='new', revision='revision', expected_container='old-id',
                                            receipt_directory=tmp_path / 'receipt')
        assert not any(method in ('POST', 'DELETE') for method, _ in state['operations'])
        assert not (tmp_path / 'receipt').exists()
    finally:
        holder.close()


def test_cutover_wait_uses_the_slowest_configured_primary_plus_health_margin(tmp_path, monkeypatch):
    release = _load_release_module()
    config = tmp_path / 'configuration'
    config.mkdir()
    (config / 'baseline.json').write_text(json.dumps({
        'voice_units': ['fixture-voice'], 'retired_units': [], 'units': ['fixture-core'], 'rtc_active': False,
    }))
    (config / 'processes.json').write_text(json.dumps({'readiness_timeout_seconds': 420}))
    (config / 'voice.json').write_text(json.dumps({'readiness_timeout_seconds': 330}))
    proxy = tmp_path / 'proxy.conf'
    proxy.write_text('    location / {\n        proxy_pass http://127.0.0.1:18093;')
    marker = tmp_path / 'marker'
    def fixture_path(name):
        text = str(name)
        if text.startswith('/etc/nginx/'):
            return proxy
        if text.startswith('/opt/universal-userio/'):
            return marker
        if text.startswith('/var/lib/'):
            return tmp_path / 'nonexistent.sqlite'
        raise AssertionError(text)
    monkeypatch.setattr(release, 'Path', fixture_path)
    monkeypatch.setattr(release, 'CONFIG', config)
    monkeypatch.setattr(release, 'BACKUP', tmp_path / 'backup')
    monkeypatch.setattr(release, 'assert_idle', lambda: None)
    calls = []
    def command(argv, **kwargs):
        if argv[:2] == ['docker', 'compose']:
            calls.append((argv, kwargs))
    monkeypatch.setattr(release, 'command', command)
    monkeypatch.setattr(release, 'install_platform_helper', lambda: None)
    monkeypatch.setattr(release, 'private_json', lambda path, value: path.write_text(json.dumps(value)))
    monkeypatch.setattr(release, 'rollback', lambda: None)
    release.cutover()
    assert len(calls) == 1
    argv, kwargs = calls[0]
    timeout = int(argv[argv.index('--wait-timeout') + 1])
    assert 420 < timeout < 500
    assert kwargs['env']['USERIO_BACKEND_HEALTH_START_PERIOD'] == '420s'
    assert kwargs['env']['USERIO_VOICE_HEALTH_START_PERIOD'] == '330s'
    template = (Path(__file__).resolve().parents[1] / 'compose.yaml').read_text()
    backend = template.split('  backend:', 1)[1].split('  voice:', 1)[0]
    voice = template.split('  voice:', 1)[1].split('  frontend:', 1)[0]
    assert 'start_period: ${USERIO_BACKEND_HEALTH_START_PERIOD:-300s}' in backend
    assert 'start_period: ${USERIO_VOICE_HEALTH_START_PERIOD:-300s}' in voice
    assert json.loads((config / 'cutover.json').read_text())['status'] == 'containers_running'


def test_replacement_timeout_bounds_hung_probes_and_restores_baseline(tmp_path, monkeypatch):
    import pytest
    import subprocess
    from types import SimpleNamespace
    release, state, holder, config, original = _replacement_fixture(tmp_path, monkeypatch, busy=False)
    try:
        path = config / 'processes.json'
        spec = json.loads(path.read_text())
        spec['readiness_timeout_seconds'] = 15
        path.write_text(json.dumps(spec))
        clock = [0.]
        monkeypatch.setattr(release.time, 'monotonic', lambda: clock[0])
        monkeypatch.setattr(release.time, 'sleep', lambda seconds: clock.__setitem__(0, clock[0] + seconds))
        probes = []
        def run(argv, **kwargs):
            if argv[:2] in (['docker', 'logs'], ['ss']):
                return SimpleNamespace(stdout='', stderr='', returncode=0)
            if state['container']['Config']['Image'] != 'new':
                return SimpleNamespace(returncode=0)
            timeout = kwargs['timeout']
            probes.append(timeout)
            clock[0] += timeout
            raise subprocess.TimeoutExpired(argv, timeout)
        monkeypatch.setattr(subprocess, 'run', run)
        with pytest.raises(RuntimeError, match='backend supervisor readiness failed'):
            release._replace_backend_locked(image='new', revision='revision', expected_container='old-id',
                                            receipt_directory=tmp_path / 'receipt')
        assert 15 < clock[0] < 100
        assert probes[-1] < probes[0]
        assert state['container']['Config']['Image'] == 'old-tag'
        assert (config / 'compose.host.json').read_bytes() == original
        assert json.loads((tmp_path / 'receipt/receipt.json').read_text())['status'] == 'rolled_back'
    finally:
        holder.close()
