import json
import importlib.util
from pathlib import Path
import pytest


ROOT = Path(__file__).resolve().parents[1]


def test_rust_only_packaging_and_disabled_process_example():
    dockerfile = (ROOT / 'Dockerfile').read_text()
    assert 'COPY --from=telegram-rust-build /build/target/release/userio-telegram-grammers /usr/local/bin/userio-telegram-grammers' in dockerfile
    assert 'COPY --chmod=u=rwX,go=rX deploy/telegram-qr-connector /opt/userio-telegram-qr' not in dockerfile
    assert 'cd /opt/userio-telegram-qr && npm ci' not in dockerfile
    example = json.loads((ROOT / 'deploy/containers/telegram-rust.process.example.json').read_text())
    assert example['command'] == ['/usr/local/bin/userio-telegram-grammers']
    default = json.loads((ROOT / 'deploy/containers/processes.example.json').read_text())
    assert all(process['name'] != 'telegram' for process in default['processes'])
    assert 'USERIO_CONNECTOR_INBOUND_BINDING' not in example['environment']


def test_installer_requires_rust_binary_and_no_legacy_runtime():
    spec = importlib.util.spec_from_file_location('release_packaging', ROOT / 'scripts/container_release.py')
    release = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(release)
    assert release.WORKERS['userio-telegram-ingress.service'][1] == ['/usr/local/bin/userio-telegram-grammers']
    assert release.backend_source_target('connectors/telegram-grammers/src/main.rs') == '/opt/userio-telegram-grammers/src/main.rs'
    release._verify_telegram_candidate({'rust_executable': True, 'legacy_telegram': False})
    for candidate in ({'rust_executable': False, 'legacy_telegram': True},
                      {'rust_executable': True, 'legacy_telegram': True}, {}):
        with pytest.raises(RuntimeError):
            release._verify_telegram_candidate(candidate)


def test_installer_rejects_legacy_supervisor_command():
    spec = importlib.util.spec_from_file_location('release_commands', ROOT / 'scripts/container_release.py')
    release = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(release)
    with pytest.raises(RuntimeError):
        release._verify_telegram_processes([{'name': 'telegram', 'command': ['node', '/opt/userio-telegram-qr/server.mjs']}])
    release._verify_telegram_processes([{'name': 'telegram', 'command': ['/usr/local/bin/userio-telegram-grammers']}])


def test_journal_is_persistent_private_and_preserved(tmp_path):
    import os
    spec = importlib.util.spec_from_file_location('release_journal', ROOT / 'scripts/container_release.py')
    release = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(release)
    directory = tmp_path / 'reaction-journal'
    directory.mkdir(mode=0o700)
    claim = directory / 'reaction-claims.sqlite'
    claim.write_bytes(b'existing claim')
    claim.chmod(0o600)
    release._verify_reaction_journal(directory, os.getuid())
    assert claim.read_bytes() == b'existing claim'
    claim.chmod(0o644)
    with pytest.raises(RuntimeError):
        release._verify_reaction_journal(directory, os.getuid())
