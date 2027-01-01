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
        assert activate._python_interpreter_for_service('agentcall-transcribe@.service', optional=True) is None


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
