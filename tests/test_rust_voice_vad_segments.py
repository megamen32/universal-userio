"""Actual capture segment ownership with numerical synthetic PCM only."""
import asyncio
import importlib
import struct
import sys
import types
from dataclasses import replace
import pytest
from test_voice_engine_fast_agent import isolate_voice_engine,bridge


def frame(level):
    return struct.pack("<hh",level,-level)*80


def config():
    return replace(bridge.BackendConfig.from_environment(),vad_threshold=240,vad_soft_threshold=80,
                   vad_soft_start_seconds=.06,end_silence_seconds=.04)


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_vad_detector=fn))
    try: gate=importlib.import_module("universal_userio.voice.agentcall_vad_detector")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_actual_capture_uses_native_vad_ownership(monkeypatch):
    constructed=[];calls=[];begun=[]
    class Detector(bridge.TurnDetector):
        def push(self,pcm):
            calls.append(("push",bytes(pcm)))
            return super().push(pcm)
        def is_soft_loud(self,pcm):
            calls.append(("level",bytes(pcm)))
            return bridge.audioop.rms(pcm,2)>=self.soft_threshold
        def pending_pcm(self):
            calls.append(("pending",))
            return b"".join(self.frames)
    def factory(*args):
        constructed.append(args)
        return Detector(**dict(zip(("threshold","start_frames","soft_threshold","soft_start_frames",
                                   "end_silence_frames","max_frames"),args)))
    install_selected(monkeypatch,factory)
    silence,hard,soft=frame(0),frame(1000),frame(100)
    frames=[(silence,1.),(hard,1.02),(hard,1.04),(silence,1.06),(hard,1.08),
            (silence,1.10),(silence,1.12),(soft,2.),(soft,2.02),(soft,2.04),(silence,2.06)]
    async def run():
        audio,out=asyncio.Queue(),asyncio.Queue()
        for pcm,at in frames:await audio.put(bridge.CapturedPCM(pcm,at))
        await audio.put(None)
        detector=bridge.build_turn_detector(config())
        await bridge.capture_remote_audio(audio,out,detector,turn_gate=types.SimpleNamespace(begin_utterance=lambda:begun.append(True)))
        first,second,terminal=out.get_nowait(),out.get_nowait(),out.get_nowait()
        assert (bytes(first),first.at)==(silence+hard*2+silence+hard,1.08)
        assert (bytes(second),second.at)==(soft*3+silence,2.04)
        assert terminal is None and begun==[True,True]
    asyncio.run(run())
    assert constructed==[(240,2,80,3,2,600)]
    assert calls==[item for pcm,_ in frames for item in (("level",pcm),("push",pcm))]+[("pending",)]


def test_missing_selected_vad_refuses_before_capture(monkeypatch):
    install_selected(monkeypatch,None)
    with pytest.raises(ValueError):bridge.build_turn_detector(config())


def test_native_exact_legacy_vad_oracle_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_vad_detector"):pytest.skip("native VAD not built")
    for args in [(240,2,80,3,2,600),(240,2,80,3,10,5),(100,1,80,15,2,600)]:
        reference=bridge.TurnDetector(**dict(zip(("threshold","start_frames","soft_threshold","soft_start_frames",
                                              "end_silence_frames","max_frames"),args)))
        actual=native.voice_vad_detector(*args)
        signal=[frame(0)]*12+[frame(1000)]*3+[frame(0)]*2+[frame(100)]*4+[frame(0)]*10
        for pcm in signal:
            assert actual.is_soft_loud(pcm)==(bridge.audioop.rms(pcm,2)>=reference.soft_threshold)
            assert actual.push(pcm)==reference.push(pcm)
            assert actual.started==reference.started
            assert actual.pending_pcm()==b"".join(reference.frames)
        actual.reset();reference.reset()
        assert not actual.started and actual.pending_pcm()==b""
        with pytest.raises(ValueError):actual.push(b"x")
