"""Actual call close staged recorder/submission; no file or provider effects."""
import asyncio
import importlib
import sys
import types
from unittest.mock import patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


class TrackingLifecycle:
    def __init__(self):
        self.events=[]
        self.reported=False
    def report_failure(self,has_failure):
        if not has_failure or self.reported:return False
        self.reported=True;self.events.append("report");return True
    def begin_finalize(self):
        self.events.append("finalize");return True
    def finish_manifest(self,present):
        self.events.append(("manifest",present))
    def begin_submission(self):
        self.events.append("submit");return True
    def observe_receipt(self,status):
        self.events.append(("receipt",status))
        return status in {"QUEUED","PROCESSING","COMPLETE","INCOMPLETE"}


def install_selected(monkeypatch, factory):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_recording_close=factory))
    try:
        gate=importlib.import_module("universal_userio.voice.agentcall_recording_close")
    except ModuleNotFoundError:
        return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


@pytest.mark.parametrize("finalized,status",[(True,"QUEUED"),(True,"UNKNOWN"),(False,None)])
def test_actual_close_uses_native_custody_and_exact_manifest(monkeypatch,finalized,status):
    state=TrackingLifecycle()
    install_selected(monkeypatch,lambda:state)
    effects=[]
    manifest=object()
    class Recorder:
        failure="fixture partial"
        def __init__(self,call_id,direction,peer_fields,**kwargs):
            effects.append(("opened",call_id,direction,dict(peer_fields)))
        def fail(self,error):effects.append(("failed",type(error).__name__))
        def finish(self):
            effects.append("finish")
            if not finalized:raise OSError("fixture finalization")
            return manifest
    def submit(value):
        assert value is manifest
        effects.append("submit")
        return {"status":status}
    async def run():
        fixture=fixtures.CallPeerSnapshotTests()
        fixture.setUp()
        try:
            recording=importlib.import_module("agentcall_recording")
            with patch.object(recording,"CallRecorder",Recorder),patch.dict(sys.modules,{"agentcall_recording_transcribe":types.SimpleNamespace(submit_transcription=submit)}):
                events,call_id,peer=await fixture.scenario()
            assert effects[0]==("opened",call_id,"outgoing",{"accountRef":"phone100","peerRef":peer,"peerLabel":fixture.target})
            assert effects.count("finish")==1
            assert effects.count("submit")==int(finalized)
            assert len([e for e in events if e.get("recordingFailure")])==1
            assert events[-1]["event"]=="ended"
            assert any("расшифровка пока не запущена" in e.get("reason","") for e in events)==(finalized and status=="UNKNOWN")
        finally:
            for call,args,kwargs in reversed(fixture._cleanups):call(*args,**kwargs)
            fixture._cleanups.clear()
    asyncio.run(run())
    expected=["report","finalize",("manifest",finalized)]
    if finalized:expected+=["submit",("receipt",status)]
    assert state.events==expected


def test_native_close_missing_refuses_before_recording_start(monkeypatch):
    install_selected(monkeypatch,None)
    async def run():
        fixture=fixtures.CallPeerSnapshotTests();fixture.setUp()
        try:
            recording=importlib.import_module("agentcall_recording")
            with patch.object(recording,"CallRecorder",side_effect=AssertionError("not admitted")) as recorder:
                events,_,_=await fixture.scenario()
            recorder.assert_not_called()
            assert events[-1]["event"]=="ended"
        finally:
            for call,args,kwargs in reversed(fixture._cleanups):call(*args,**kwargs)
            fixture._cleanups.clear()
    asyncio.run(run())
