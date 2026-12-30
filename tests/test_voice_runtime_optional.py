from universal_userio.voice_runtime import voice_runtime_plan


def test_base_environment_starts_no_voice_workers():
    plan = voice_runtime_plan({})
    assert plan.matrix_inbound is False
    assert plan.question_phone is False
    assert plan.telemost_recorder is False


def test_explicit_matrix_accounts_enable_only_matrix_voice_worker():
    plan = voice_runtime_plan({"USERIO_MATRIX_INBOUND_ACCOUNTS": "matrix:one"})
    assert plan.matrix_inbound is True
    assert plan.question_phone is False
    assert plan.telemost_recorder is False


def test_question_phone_requires_complete_pinned_configuration():
    env = {
        "USERIO_QUESTION_PHONE_ENABLED": "1",
        "USERIO_QUESTION_PHONE_ACCOUNT": "phone:fixture",
        "USERIO_QUESTION_PHONE_TARGET_REF": "agentcall.owner",
        "USERIO_QUESTION_PHONE_ACTOR": "owner",
        "USERIO_QUESTION_PHONE_STORE_GENERATION": "generation-1",
    }
    plan = voice_runtime_plan(env)
    assert plan.question_phone is True


def test_explicit_telemost_recorder_enables_resume():
    assert voice_runtime_plan({"USERIO_TELEMOST_LOCAL": "1"}).telemost_recorder is True
    assert voice_runtime_plan({"USERIO_TELEMOST_SSH_HOST": "192.168.2.5"}).telemost_recorder is True
    assert voice_runtime_plan({"USERIO_TELEMOST_SSH_HOST": "untrusted.example"}).telemost_recorder is False


import json
import os
import signal
import socket
import subprocess
import sys
import time
from urllib.error import URLError
from urllib.request import Request, urlopen

import pytest

from universal_userio.telemost.recorder_config import APPROVED_SSH_HOSTS, recorder_mode


@pytest.mark.parametrize("environment,expected", [
    ({}, None),
    ({"USERIO_TELEMOST_LOCAL": "1"}, "local"),
    ({"USERIO_TELEMOST_LOCAL": "0"}, None),
    ({"USERIO_TELEMOST_SSH_HOST": "untrusted.example"}, None),
    ({"USERIO_TELEMOST_SSH_HOST": ""}, None),
    ({"USERIO_TELEMOST_SSH_HOST": sorted(APPROVED_SSH_HOSTS)[0]}, "ssh"),
    ({"USERIO_TELEMOST_SSH_HOST": sorted(APPROVED_SSH_HOSTS)[-1]}, "ssh"),
    ({"USERIO_TELEMOST_LOCAL": " 1"}, None),
    ({"USERIO_TELEMOST_LOCAL": "1\n"}, None),
    ({"USERIO_TELEMOST_SSH_HOST": " " + sorted(APPROVED_SSH_HOSTS)[0]}, None),
    ({"USERIO_TELEMOST_SSH_HOST": sorted(APPROVED_SSH_HOSTS)[-1] + "\t"}, None),
    ({"USERIO_TELEMOST_LOCAL": " 1", "USERIO_TELEMOST_SSH_HOST": "untrusted.example"}, None),
    ({"USERIO_TELEMOST_LOCAL": " 1", "USERIO_TELEMOST_SSH_HOST": sorted(APPROVED_SSH_HOSTS)[0]}, "ssh"),
    ({"USERIO_TELEMOST_LOCAL": "1", "USERIO_TELEMOST_SSH_HOST": "untrusted.example"}, "local"),
])
def test_recorder_mode_table(environment, expected):
    assert recorder_mode(environment) == expected
    # Worker eligibility must agree with the exact existing command selection.
    assert voice_runtime_plan(environment).telemost_recorder is (expected is not None)


def test_meetings_command_uses_the_shared_recorder_decision(monkeypatch):
    from universal_userio.telemost.meetings import Meetings
    meetings = Meetings(None, root="/nonexistent")
    for name in ("USERIO_TELEMOST_LOCAL", "USERIO_TELEMOST_SSH_HOST"):
        monkeypatch.delenv(name, raising=False)
    with pytest.raises(RuntimeError):
        meetings._command()
    monkeypatch.setenv("USERIO_TELEMOST_SSH_HOST", sorted(APPROVED_SSH_HOSTS)[0])
    assert "roomhacker@" + sorted(APPROVED_SSH_HOSTS)[0] in meetings._command()


BOOT = """import json, os, sys
class Block:
    # Stand-in for a base-only install: voice modules cannot be imported.
    names = ('universal_userio.matrix_inbound_calls', 'universal_userio.question_phone_gateway',
             'universal_userio.telemost.meetings')
    def find_spec(self, name, path=None, target=None):
        if name in self.names:
            with open(os.environ['IMPORT_LOG'], 'a') as log:
                log.write(name + '\\n')
            raise ImportError('voice extras are not installed: ' + name)
sys.meta_path.insert(0, Block())
from universal_userio import native_fast_agent as _n
# Inference is not under test: skip only the Python/Fast Agent version guard.
_n.FastAgentDraftGenerator.__init__ = _n.OpenAICompatibleDraftGenerator.__init__
from universal_userio import runtime
runtime.main()
"""


def _boot(tmp_path, extra_env, script=BOOT):
    from universal_userio.store import SQLiteUserIOStore
    store = SQLiteUserIOStore(tmp_path / "state.sqlite")
    store.close()
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    env = {"PATH": os.environ["PATH"], "PYTHONPATH": os.path.join(os.getcwd(), "src"),
           "HOME": str(tmp_path), "USERIO_DB_PATH": str(tmp_path / "state.sqlite"),
           "USERIO_API_TOKEN": "fixture", "USERIO_AI_ENDPOINT": "http://127.0.0.1:1",
           "USERIO_AI_TOKEN": "fixture", "USERIO_AI_MODEL": "fixture", "USERIO_PORT": str(port),
           "USERIO_OWNER_SEED_FILE": str(tmp_path / "absent"),
           "IMPORT_LOG": str(tmp_path / "imports"), **extra_env}
    proc = subprocess.Popen([sys.executable, "-c", script], env=env,
                            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    return proc, port


def _read(proc, port):
    request = Request(f"http://127.0.0.1:{port}/v1/conversations",
                      headers={"Authorization": "Bearer fixture"})
    for _ in range(300):
        try:
            with urlopen(request, timeout=2) as response:
                return response.status
        except URLError:
            if proc.poll() is not None:
                raise AssertionError(proc.stderr.read().decode())
            time.sleep(0.05)
    raise AssertionError("runtime did not answer")


def _stop(proc):
    if proc.poll() is None:
        proc.send_signal(signal.SIGINT)
    proc.wait(timeout=10)
    proc.stderr.close()


def test_base_only_runtime_serves_a_read_and_starts_no_voice_worker(tmp_path):
    proc, port = _boot(tmp_path, {})
    try:
        assert _read(proc, port) == 200
    finally:
        _stop(proc)
    assert not (tmp_path / "imports").exists()


RESUME = BOOT.replace("sys.meta_path.insert(0, Block())", """from universal_userio.telemost import meetings as _m
def _watch(self, identity, owner):
    with open(os.environ['WATCH_LOG'], 'a') as log:
        log.write(identity + '\\n')
_m.Meetings._watch = _watch
_m.ROOT = __import__('pathlib').Path(os.environ['TELEMOST_ROOT'])
_m.Meetings.__init__.__defaults__ = (_m.ROOT,)""")


def test_configured_recorder_resumes_an_unfinished_recording(tmp_path):
    root = tmp_path / "telemost"
    meeting = "11111111-1111-4111-8111-111111111111"
    (root / meeting).mkdir(parents=True)
    (root / meeting / "meeting.json").write_text(
        json.dumps({"id": meeting, "owner": "owner", "status": "recording"}))
    proc, port = _boot(tmp_path, {"USERIO_TELEMOST_LOCAL": "1", "TELEMOST_ROOT": str(root),
                                  "WATCH_LOG": str(tmp_path / "watch")}, RESUME)
    try:
        assert _read(proc, port) == 200
        for _ in range(100):
            if (tmp_path / "watch").exists():
                break
            time.sleep(0.05)
    finally:
        _stop(proc)
    assert (tmp_path / "watch").read_text().split() == [meeting]
