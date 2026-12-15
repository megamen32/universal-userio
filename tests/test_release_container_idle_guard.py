"""Exercise the guard's actual remote shell with synthetic host command outputs."""
import importlib.util
import os
from pathlib import Path
import subprocess

import pytest


@pytest.mark.parametrize('scenario,allowed', [
    ('unrelated', True), ('asterisk', False), ('listener', False),
    ('inspect_failed', False), ('inventory_changed', False), ('top_empty', False),
    ('ps_failed', False), ('namespace_failed', False),
])
def test_real_guard_remote_shell(tmp_path, monkeypatch, scenario, allowed):
    path = Path(__file__).resolve().parents[1] / 'scripts/container_release.py'
    spec = importlib.util.spec_from_file_location('release_guard_synthetic', path)
    guard = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(guard)
    fake = tmp_path / 'bin'
    fake.mkdir()
    scripts = {
        'hostname': 'echo test-host',
        'systemctl': 'echo inactive',
        'pgrep': 'exit 1',
        'sudo': 'shift; exec "$@"',
        'ss': 'if [ "$SCENARIO" = listener ] && [ "${IN_CONTAINER:-}" = yes ]; then echo "tcp LISTEN 0 10 0.0.0.0:5060 0.0.0.0:*"; fi; exit 0',
        'nsenter': '[ "$SCENARIO" != namespace_failed ] || exit 1; shift; shift; shift; IN_CONTAINER=yes; export IN_CONTAINER; exec "$@"',
        'docker': '''case "$1 $2" in
          'ps -q') [ "$SCENARIO" != ps_failed ] || exit 1; if [ "$SCENARIO" = inventory_changed ] && [ -e "$STATE" ]; then echo changed; else echo abc; fi; touch "$STATE";;
          'inspect --format') [ "$SCENARIO" != inspect_failed ] || exit 1; echo 123;;
          'top abc') [ "$SCENARIO" != top_empty ] || exit 0; echo COMMAND; if [ "$SCENARIO" = asterisk ]; then echo asterisk; fi; echo postgres;;
          *) exit 1;; esac''',
    }
    for name, body in scripts.items():
        script = fake / name
        script.write_text('#!/bin/sh\n' + body + '\n')
        script.chmod(0o755)
    env = dict(os.environ, PATH=str(fake) + ':/usr/bin:/bin', SCENARIO=scenario, STATE=str(tmp_path / 'state'))
    monkeypatch.setattr(guard, 'ASTERISK_HOSTS', [('host', 'test-host')])
    monkeypatch.setattr(guard, 'output', lambda args: subprocess.check_output(['sh', '-c', args[-1]], env=env, text=True).strip())
    monkeypatch.setattr(guard, 'command', lambda *a, **kw: None)
    monkeypatch.setattr(guard, 'Path', lambda p: tmp_path if p == '/var/lib/universal-userio' else Path(p))
    if allowed:
        guard.assert_idle()
    else:
        with pytest.raises((RuntimeError, subprocess.CalledProcessError)):
            guard.assert_idle()
