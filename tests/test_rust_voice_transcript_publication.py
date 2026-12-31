"""Actual worker publication to private synthetic archive; no real media."""
import importlib
import json
import os
import sys
import types
from unittest.mock import Mock
import pytest
import test_portable_transcription as original
from test_rust_voice_transcription_chunk import fixture


def install_selected(monkeypatch, writer):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,archive_artifact_write=writer))
    try:gate=importlib.import_module("universal_userio.voice.agentcall_transcription_publication")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_native_worker_publishes_side_artifacts_before_terminal(monkeypatch,tmp_path):
    manifest=fixture(monkeypatch,tmp_path)
    writes=[]
    def writer(fd,payload):
        assert os.fstat(fd.fileno()).st_size==0
        writes.append(payload)
        fd.write(payload);fd.flush();os.fsync(fd.fileno());return len(payload)
    install_selected(monkeypatch,writer)
    result=original.transcribe.transcribe_manifest(manifest,transcribe=Mock(return_value={"text":"fixture"}))
    assert result["status"]=="COMPLETE"
    assert (manifest.parent/"transcript.txt").read_bytes() in writes
    assert (manifest.parent/"timeline.md").read_bytes() in writes
    assert writes[-1]==(manifest.parent/"transcript.json").read_bytes()
    assert json.loads(writes[-1])["status"]=="COMPLETE"


def test_side_publication_failure_never_exposes_false_complete_and_no_replay(monkeypatch,tmp_path):
    manifest=fixture(monkeypatch,tmp_path)
    output=manifest.parent/"transcript.json"
    write=original.transcribe.write_bytes
    def fail(path,payload):
        if path.name=="timeline.md":raise OSError("fixture disk outage")
        return write(path,payload)
    monkeypatch.setattr(original.transcribe,"write_bytes",fail)
    provider=Mock(return_value={"text":"fixture"})
    with pytest.raises(OSError):original.transcribe.transcribe_manifest(manifest,transcribe=provider)
    assert provider.call_count==2
    assert json.loads(output.read_text())["status"]=="PROCESSING"
    monkeypatch.setattr(original.transcribe,"write_bytes",write)
    recovered=original.transcribe.transcribe_manifest(manifest,transcribe=provider)
    assert provider.call_count==2 and recovered["status"]=="INCOMPLETE"
    assert recovered["error"]=="InterruptedJob"


def test_native_wrong_artifact_bytes_do_not_replace_old_result(monkeypatch,tmp_path):
    manifest=fixture(monkeypatch,tmp_path)
    target=manifest.parent/"timeline.md"
    target.write_bytes(b"fixture prior")
    def writer(fd,payload):
        fd.write(b"!"*len(payload));fd.flush();os.fsync(fd.fileno());return len(payload)
    install_selected(monkeypatch,writer)
    with pytest.raises(ValueError):original.transcribe.write_bytes(target,b"fixture new")
    assert target.read_bytes()==b"fixture prior"
