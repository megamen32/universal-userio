"""Offline preflight checks for the installed voice native-core ABI."""
import importlib.util
from pathlib import Path
import sys
from types import SimpleNamespace
from unittest.mock import patch

SCRIPT = Path(__file__).parents[1] / 'deploy/activate-userio-voice.py'
spec = importlib.util.spec_from_file_location('activate_userio_voice', SCRIPT)
activate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(activate)


def test_service_python_interpreter_comes_from_systemd_execstart():
    definition = f'{{ path={sys.executable} ; argv[]={sys.executable} -m gateway ; ignore_errors=no }}'
    with patch.object(activate.subprocess, 'check_output', side_effect=['loaded', definition]) as call:
        assert activate._python_interpreter_for_service('agentcall-gatewayd.service') == sys.executable
    assert call.call_count == 2


def test_absent_transcriber_template_is_optional():
    with patch.object(activate.subprocess, 'check_output', return_value='not-found'):
        assert activate._python_interpreter_for_service('agentcall-transcribe@abi-preflight.service', optional=True) is None


def test_native_preflight_probes_both_voice_exports_in_service_python():
    with patch.object(
        activate.subprocess, 'run', return_value=SimpleNamespace(returncode=0, stderr='')
    ) as run:
        activate._check_voice_abi3('agentcall-gatewayd.service', sys.executable)
    command = run.call_args.args[0]
    assert command[:3] == [sys.executable, '-I', '-c']
    assert all(name in command[3] for name in activate.VOICE_ABI3_EXPORTS)


def test_missing_native_exports_stop_activation_with_wheel_guidance():
    result = SimpleNamespace(
        returncode=1,
        stderr='ImportError: cannot import name voice_pcm16_levels from _userio_core',
    )
    with patch.object(activate.subprocess, 'run', return_value=result):
        try:
            activate._check_voice_abi3('agentcall-gatewayd.service', sys.executable)
        except RuntimeError as error:
            message = str(error)
        else:
            raise AssertionError('missing ABI3 exports must block voice activation')
    assert 'agentcall-gatewayd.service' in message
    assert 'voice_pcm16_levels' in message and 'voice_resample_pcm16' in message
    assert 'update the userio-core wheel' in message


def test_activation_preflight_uses_a_named_transcriber_without_starting_it(tmp_path):
    import hashlib
    import json
    import subprocess
    import pytest

    runtime = tmp_path / 'runtime'
    voice = runtime / 'src/universal_userio/voice'
    voice.mkdir(parents=True)
    source = voice / 'fixture.py'
    source.write_text('pass\n')
    adapter = tmp_path / 'adapter.py'
    adapter.write_text('pass\n')
    digest = hashlib.sha256(source.read_bytes()).hexdigest()
    manifest = tmp_path / 'manifest.json'
    metadata = {'commit': 'fixture', 'entries': [{'path': source.relative_to(runtime).as_posix(), 'sha256': digest}]}
    manifest.write_text(json.dumps(metadata))
    (runtime / '.userio-release.json').write_text(json.dumps(metadata))
    argv = ['activate', '--runtime', str(runtime), '--manifest', str(manifest),
            '--adapter', str(adapter), '--adapter-sha256', digest, '--receipt', str(tmp_path / 'receipt')]
    class PreflightComplete(Exception):
        pass

    for state in ('not-found', 'loaded', 'permission-error'):
        commands = []
        probes = []
        def show(command, **kwargs):
            commands.append(command)
            if command[0] == 'asterisk':
                return ''
            assert command[:2] == ['systemctl', 'show']
            unit = command[-1]
            if unit.endswith('@.service'):
                raise subprocess.CalledProcessError(1, command, stderr='invalid template unit')
            if unit == 'agentcall-transcribe@abi-preflight.service':
                if state == 'permission-error':
                    raise subprocess.CalledProcessError(1, command, stderr='permission denied')
                if '--property=LoadState' in command:
                    return state
            return 'loaded' if '--property=LoadState' in command else f'path={sys.executable}'
        def probe(command, **kwargs):
            assert command[0] == sys.executable
            probes.append(command)
            return SimpleNamespace(returncode=int(state == 'loaded' and len(probes) == 2),
                                   stderr='missing ABI fixture')
        with patch.object(sys, 'argv', argv), patch.object(activate.os, 'geteuid', return_value=0), \
                patch.object(Path, 'iterdir', return_value=iter(())), \
                patch.object(Path, 'mkdir', side_effect=PreflightComplete), \
                patch.object(activate.subprocess, 'check_output', side_effect=show), \
                patch.object(activate.subprocess, 'run', side_effect=probe):
            if state == 'not-found':
                with pytest.raises(PreflightComplete):
                    activate.main()
            elif state == 'loaded':
                with pytest.raises(RuntimeError, match='missing the required ABI3'):
                    activate.main()
            else:
                with pytest.raises(subprocess.CalledProcessError, match='returned non-zero'):
                    activate.main()
        assert any(command[-1] == 'agentcall-transcribe@abi-preflight.service' for command in commands)
        assert len(probes) == (2 if state == 'loaded' else 1)
