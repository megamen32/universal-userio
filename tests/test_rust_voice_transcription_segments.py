"""Actual worker provider-response projection before transcript publication."""
import importlib
import sys
import types
from unittest.mock import Mock
import pytest
import test_portable_transcription as original
from test_rust_voice_transcription_chunk import fixture


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_recognized_segments=fn))
    try:gate=importlib.import_module("universal_userio.voice.agentcall_transcription_segments")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_actual_worker_selected_segment_projection_and_timeline(monkeypatch,tmp_path):
    manifest=fixture(monkeypatch,tmp_path)
    seen=[]
    def projection(value,offset,duration):
        seen.append((value,offset,duration))
        return [{"start":offset,"end":offset+duration,"text":"fixture segment","timingSource":"provider_segment"}]
    install_selected(monkeypatch,projection)
    value={"text":"fixture segment","segments":[{"text":"fixture segment","start":0,"end":0.0005}]}
    provider=Mock(return_value=value)
    result=original.transcribe.transcribe_manifest(manifest,transcribe=provider)
    assert provider.call_count==2
    assert result["status"]=="COMPLETE" and result["timelineStatus"]=="AVAILABLE"
    assert [row["start"] for row in result["tracks"]["caller"]["segments"]]==[0.0005]
    assert [row["start"] for row in result["tracks"]["assistant"]["segments"]]==[0]
    assert seen==[(value,0.0005,0.0005),(value,0,0.0005)]


def test_selected_segment_refusal_retains_incomplete_without_provider_replay(monkeypatch,tmp_path):
    manifest=fixture(monkeypatch,tmp_path)
    def refusal(*args):raise ValueError("fixture invalid timestamp")
    install_selected(monkeypatch,refusal)
    provider=Mock(return_value={"text":"fixture"})
    result=original.transcribe.transcribe_manifest(manifest,transcribe=provider)
    assert provider.call_count==1 and result["status"]=="INCOMPLETE"
    assert result["error"]=="ValueError" and not result["timeline"]


def test_native_exact_segment_oracle_if_built():
    from universal_userio.voice.agentcall_transcription_segments import _legacy_recognized_segments
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_recognized_segments"):pytest.skip("native segments not built")
    valid=[
        "\x1cfixture\x1f",{"text":"  "},
        {"text":"fixture","segments":[{"text":"\x1c first \x1f","start":0.0001,"end":0.2},{"text":"second","start":0.20001,"end":1.02}]},
        {"text":"","segments":[{"text":" ","start":0,"end":1}]},
        {"text":"","segments":[]},
    ]
    for value in valid:
        for offset in (0.,0.00000000001,12345.6789):
            assert native.voice_recognized_segments(value,offset,1.)==_legacy_recognized_segments(value,offset,1.)
    for value in (
        {"text":"fixture","segments":[]},
        {"text":"","segments":[{"text":"", "start":False,"end":1}]},
        {"text":"","segments":[{"text":"", "start":0,"end":1.02001}]},
        {"text":"","segments":[{"text":"", "start":float("nan"),"end":1}]},
        {"text":"","segments":[{"text":"", "start":1,"end":1.01}]},
        {"text":"","segments":None},
    ):
        with pytest.raises(ValueError):native.voice_recognized_segments(value,0.,1.)
