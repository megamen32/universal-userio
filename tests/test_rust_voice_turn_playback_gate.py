"""Selected gate through real VAD/STT/PCM writer lifecycle; synthetic only."""
import asyncio
import importlib
import sys
import types
import pytest
import test_voice_engine_turn_timing_regression as timing


class TrackingGate:
    def __init__(self):
        self.pending=0
        self.stopped=False
        self.events=[]
    def begin(self):
        self.pending+=1
        self.events.append("begin")
    def finish(self):
        self.pending=max(0,self.pending-1)
        self.events.append("finish")
    def set_stop(self):
        self.stopped=True
        self.events.append("set")
    def clear_stop(self):
        self.stopped=False
        self.events.append("clear")


def install_selected(monkeypatch, factory):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_turn_playback_gate=factory))
    try:
        gate=importlib.import_module("universal_userio.voice.agentcall_turn_playback_gate")
    except ModuleNotFoundError:
        return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


@pytest.mark.parametrize("transcript",["fixture confirmed speech",""])
def test_selected_actual_capture_recognition_writer_gate(monkeypatch,transcript):
    states=[]
    def factory():
        state=TrackingGate();states.append(state);return state
    install_selected(monkeypatch,factory)
    timing.test_pending_older_chunk_waits_during_collection_and_stt(monkeypatch,transcript)
    assert len(states)==1
    assert states[0].events==(["begin","set","finish"] if transcript else ["begin","finish"])
    assert states[0].pending==0 and states[0].stopped is bool(transcript)


def test_selected_hangup_unblocks_writer_without_releasing_candidate(monkeypatch):
    state=TrackingGate()
    install_selected(monkeypatch,lambda:state)
    timing.test_hangup_releases_a_pending_reply_without_sending_pcm()
    assert state.pending==1 and state.events==["begin"]


def test_selected_missing_native_gate_refuses_session(monkeypatch):
    install_selected(monkeypatch,None)
    with pytest.raises(ValueError):timing.bridge.TurnPlaybackGate()
