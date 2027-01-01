import importlib.util
from pathlib import Path
import subprocess
import sys
from unittest.mock import Mock

MODULE = Path(__file__).parents[1] / 'src/universal_userio/voice/agentcall_phone_tts.py'
spec = importlib.util.spec_from_file_location('phone_tts_transport', MODULE)
phone_tts = importlib.util.module_from_spec(spec)
spec.loader.exec_module(phone_tts)


def command_for(monkeypatch, jump):
    monkeypatch.setenv('AGENTCALL_PHONE_SSH_TARGET', 'test-voice-device')
    if jump is None:
        monkeypatch.delenv('AGENTCALL_PHONE_TTS_SSH_JUMP', raising=False)
    else:
        monkeypatch.setenv('AGENTCALL_PHONE_TTS_SSH_JUMP', jump)
    process = Mock()
    popen = Mock(return_value=process)
    monkeypatch.setattr(phone_tts.subprocess, 'Popen', popen)
    worker = phone_tts.WarmPhoneTts()
    monkeypatch.setattr(worker, '_event', lambda _: {'event': 'ready', 'run_tag': worker._tag})
    worker._ensure()
    return popen.call_args.args[0]


def test_remote_gateway_uses_operator_selected_jump(monkeypatch):
    command = command_for(monkeypatch, 'test-jump')
    assert command[command.index('-J') + 1] == 'test-jump'
    assert 'test-voice-device' in command
    assert '-p' not in command and '-i' not in command


def test_configured_device_without_jump(monkeypatch):
    command = command_for(monkeypatch, None)
    assert '-J' not in command
    assert 'test-voice-device' in command


def test_service_can_use_its_scoped_verified_ssh_config(monkeypatch):
    monkeypatch.setenv('AGENTCALL_PHONE_TTS_SSH_CONFIG', '/etc/agentcall-tts-ssh-config')
    command = command_for(monkeypatch, 'voice-sdk-host')
    assert command[command.index('-F') + 1] == '/etc/agentcall-tts-ssh-config'
    assert command[command.index('-J') + 1] == 'voice-sdk-host'
    assert 'StrictHostKeyChecking=yes' in command

def test_standalone_voice_directory_imports_warm_phone_tts(tmp_path):
    script = (
        'import sys; sys.path.insert(0, sys.argv[1]); '
        'from agentcall_phone_tts import WarmPhoneTts, phone_ssh_command; '
        'assert callable(WarmPhoneTts) and callable(phone_ssh_command)'
    )
    result = subprocess.run(
        [sys.executable, '-S', '-c', script, str(MODULE.parent)],
        cwd=tmp_path, capture_output=True, text=True, timeout=10,
    )
    assert result.returncode == 0, result.stderr
