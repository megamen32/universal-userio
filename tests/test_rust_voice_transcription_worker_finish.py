"""Actual transcription worker cached terminal receipt, no audio or provider."""
import fcntl
import importlib
import json
import os
import sys
import types
from unittest.mock import Mock
import pytest
import test_portable_transcription as original
from test_rust_voice_transcription_claim import CALL,UNIT


def fixture(monkeypatch,tmp_path,status="PROCESSING"):
    folder=tmp_path/CALL;folder.mkdir()
    manifest=folder/"manifest.json"
    job=folder/"transcription-job.json"
    output=folder/"transcript.json"
    monkeypatch.setattr(original.transcribe,"validate_manifest",lambda value:(manifest,{"callId":CALL}))
    job.write_text(json.dumps({"callId":CALL,"unit":UNIT,"submitAttempts":1,
        "status":"SUBMIT_FAILED","error":"OldSubmitError"}))
    output.write_text(json.dumps({"callId":CALL,"status":status}))
    return manifest,job,output


def install_selected(monkeypatch,complete,writer):
    evaluate=lambda _:None
    module=types.SimpleNamespace(evaluate=evaluate,voice_transcription_complete=complete,
                                  archive_manifest_write=writer)
    monkeypatch.setitem(sys.modules,"_userio_core",module)
    gate=importlib.import_module("universal_userio.voice.agentcall_transcription_claim")
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_cached_interrupted_result_reconciles_under_same_lock_and_native_fd(monkeypatch,tmp_path):
    manifest,job,output=fixture(monkeypatch,tmp_path)
    calls=[]
    def complete(call,current,result):
        lock=os.open(tmp_path/".capacity.lock",os.O_RDWR)
        try:
            with pytest.raises(BlockingIOError):fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        finally:os.close(lock)
        calls.append(("decision",call,current,result))
        result_status=result["status"]
        return {**current,"submissionError":current["error"],"status":result_status,"error":result["error"]}
    def writer(fd,payload):
        assert fd.name is not None and os.fstat(fd.fileno()).st_size==0
        calls.append(("write",json.loads(payload)))
        fd.write(payload);fd.flush();os.fsync(fd.fileno());return len(payload)
    install_selected(monkeypatch,complete,writer)
    provider=Mock(side_effect=AssertionError("no replay"))
    result=original.transcribe.transcribe_manifest(manifest,transcribe=provider)
    provider.assert_not_called()
    assert result["status"]=="INCOMPLETE" and result["error"]=="InterruptedJob"
    assert [entry[0] for entry in calls]==["decision","write"]
    assert json.loads(job.read_text())==calls[-1][1]
    assert json.loads(output.read_text())==result
    assert json.loads(job.read_text())["submissionError"]=="OldSubmitError"


def test_worker_terminal_foreign_claim_refuses_without_overwrite(monkeypatch,tmp_path):
    manifest,job,output=fixture(monkeypatch,tmp_path,"COMPLETE")
    foreign={"callId":"foreign","unit":UNIT,"status":"QUEUED"}
    job.write_text(json.dumps(foreign))
    provider=Mock()
    with pytest.raises(ValueError):original.transcribe.transcribe_manifest(manifest,transcribe=provider)
    provider.assert_not_called();assert json.loads(job.read_text())==foreign


def test_native_temp_wrong_bytes_never_replace_existing_job(monkeypatch,tmp_path):
    manifest,job,output=fixture(monkeypatch,tmp_path,"COMPLETE")
    before=job.read_bytes()
    def complete(call,current,result):
        return {**current,"status":"COMPLETE"}
    def wrong_writer(fd,payload):
        fd.write(b"!"*len(payload));fd.flush();os.fsync(fd.fileno())
        return len(payload)
    install_selected(monkeypatch,complete,wrong_writer)
    with pytest.raises(ValueError):original.transcribe.transcribe_manifest(manifest,transcribe=Mock())
    assert job.read_bytes()==before


@pytest.mark.parametrize("version",[2,3])
def test_cached_timeline_revision_retains_its_own_claim(monkeypatch,tmp_path,version):
    manifest,job,output=fixture(monkeypatch,tmp_path,"COMPLETE")
    timeline_job=job.with_name(f"timeline-job-v{version}.json")
    timeline_output=output.with_name(f"transcript-v{version}.json")
    timeline_job.write_text(json.dumps({"callId":CALL,"status":"PROCESSING",
        "purpose":f"parallel speech timelines {version}"}))
    timeline_output.write_text(output.read_text())
    before=job.read_bytes()
    provider=Mock(side_effect=AssertionError("no replay"))
    result=original.transcribe.transcribe_manifest(manifest,transcribe=provider,timeline_revision=version)
    provider.assert_not_called();assert result["status"]=="COMPLETE"
    assert json.loads(timeline_job.read_text())["status"]=="COMPLETE"
    assert job.read_bytes()==before
