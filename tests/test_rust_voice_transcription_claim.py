"""Original durable submission claim and worker callback; synthetic files only."""
import importlib
import json
import os
import sys
import types
from unittest.mock import Mock
import pytest
import test_portable_transcription as original

CALL="123e4567-e89b-12d3-a456-426614174003"
UNIT="agentcall-transcribe@"+CALL+".service"


def fixture(monkeypatch,tmp_path):
    folder=tmp_path/CALL;folder.mkdir()
    manifest=folder/"manifest.json"
    monkeypatch.setattr(original.transcribe,"validate_manifest",lambda value:(manifest,{"callId":CALL}))
    return manifest,folder/"transcription-job.json"


def install_selected(monkeypatch,reserve,fail):
    evaluate=lambda _:None
    def writer(fd,payload):
        fd.write(payload);fd.flush();os.fsync(fd.fileno());return len(payload)
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,
        voice_transcription_reserve=reserve,voice_transcription_fail=fail,archive_manifest_write=writer))
    try:
        gate=importlib.import_module("universal_userio.voice.agentcall_transcription_claim")
    except ModuleNotFoundError:
        return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_native_claim_refusal_before_any_dispatch(monkeypatch,tmp_path):
    manifest,claim=fixture(monkeypatch,tmp_path)
    def refuse(*args):raise ValueError("fixture refusal")
    install_selected(monkeypatch,refuse,refuse)
    start=Mock();monkeypatch.setattr(original.transcribe,"_start_transcription",start)
    with pytest.raises(ValueError,match="fixture refusal"):original.transcribe.submit_transcription(manifest)
    start.assert_not_called();assert not claim.exists()


def test_actual_native_claim_before_spawn_and_stale_failure(monkeypatch,tmp_path):
    manifest,claim=fixture(monkeypatch,tmp_path)
    calls=[]
    def reserve(call,previous):
        calls.append(("reserve",call,previous))
        if previous is not None:return False,previous
        return True,{"callId":CALL,"unit":UNIT,"submitAttempts":1,"status":"QUEUED"}
    def fail(call,current,attempt,reason):
        calls.append(("fail",call,current,attempt,reason))
        return None
    install_selected(monkeypatch,reserve,fail)
    def start(job):
        assert json.loads(claim.read_text())==job
        assert original.transcribe.submit_transcription(manifest)==job
        claim.write_text(json.dumps({**job,"status":"COMPLETE"}))
        raise RuntimeError("fixture manager ambiguous")
    monkeypatch.setattr(original.transcribe,"_start_transcription",start)
    with pytest.raises(RuntimeError,match="could not be queued"):original.transcribe.submit_transcription(manifest)
    assert json.loads(claim.read_text())["status"]=="COMPLETE"
    assert [entry[0] for entry in calls]==["reserve","reserve","fail"]
    assert calls[-1][-2:]==(1,"RuntimeError")


@pytest.mark.parametrize("bad",["callId","unit"])
def test_failed_job_never_spawns_foreign_service(monkeypatch,tmp_path,bad):
    manifest,claim=fixture(monkeypatch,tmp_path)
    previous={"callId":CALL,"unit":UNIT,"submitAttempts":1,"status":"SUBMIT_FAILED"}
    previous[bad]="foreign"
    claim.write_text(json.dumps(previous))
    start=Mock();monkeypatch.setattr(original.transcribe,"_start_transcription",start)
    with pytest.raises(ValueError):original.transcribe.submit_transcription(manifest)
    start.assert_not_called();assert json.loads(claim.read_text())==previous
