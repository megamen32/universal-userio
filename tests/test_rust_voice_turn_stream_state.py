"""Actual voice turn queue/playback state with synthetic text/fake PCM."""
import asyncio
import importlib
import sys
import types
from unittest.mock import AsyncMock,Mock
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


class Tracking:
    def __init__(self):self.open=True;self.events=[]
    def add_audio(self,duration):self.events.append(("add",duration))
    def take_audio(self,duration):self.events.append(("take",duration))
    def playback_started(self,now,duration):self.events.append(("start",duration))
    def playback_finished(self,now):self.events.append(("end",))
    def discard_current(self):self.events.append(("discard",))
    def coverage(self,now):self.events.append(("coverage",));return 0.
    def quiet_due(self,*args):return False
    def close(self):self.open=False;self.events.append(("close",))


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_turn_stream_state=fn))
    try:gate=importlib.import_module("universal_userio.voice.agentcall_turn_stream_state")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_native_state_owns_actual_queue_playback_and_close(monkeypatch):
    state=Tracking();install_selected(monkeypatch,lambda started:state)
    bridge=fixtures.bridge
    async def run():
        events=[];sent=[]
        pcm=bridge.SpeechPCM(bytes(320),8000,applied_speed=1.0)
        class Brain:
            config=types.SimpleNamespace(fast_agent_timeout=1)
            def reply_stream(self,_,on_phrase):
                on_phrase("Ответ.");return "Ответ."
        class Speech:
            config=types.SimpleNamespace(speech_speed=1.0)
            async def _synthesize_with_fallback(self,phrase):return pcm
        class Broker:
            async def emit(self,event):events.append(event)
        async def send(writer,chunks,hung_up,stop=None,**kwargs):
            sent.extend(chunks)
            if callback:=kwargs.get("on_first_pcm"):callback()
        monkeypatch.setattr(bridge,"send_pcm_stream",send)
        answer=await asyncio.wait_for(bridge.stream_voice_turn(object(),Broker(),"fixture","fixture",
            Brain(),Speech(),asyncio.Event(),asyncio.Event(),peer_fields={},acknowledgement=("Подождите.",pcm)),2)
        assert answer=="Ответ." and len(sent)==2
        assert [event["text"] for event in events]==["Подождите.","Ответ."]
    asyncio.run(run())
    assert [event[0] for event in state.events]==["add","take","start","end","discard","close"]
    assert state.events[0][1]==state.events[1][1]==state.events[2][1]>0 and not state.open


def test_missing_native_stream_state_refuses_before_model(monkeypatch):
    install_selected(monkeypatch,None)
    bridge=fixtures.bridge
    model=Mock(return_value="fixture answer");synthesis=AsyncMock(return_value=bridge.SpeechPCM(bytes(320),8000,applied_speed=1.0))
    monkeypatch.setattr(bridge,"send_pcm_stream",AsyncMock())
    async def run():
        with pytest.raises(ValueError):
            await bridge.stream_voice_turn(object(),types.SimpleNamespace(emit=AsyncMock()),"fixture","fixture",
                types.SimpleNamespace(reply=model),types.SimpleNamespace(_synthesize_with_fallback=synthesis),
                asyncio.Event(),asyncio.Event(),peer_fields={})
        model.assert_not_called();synthesis.assert_not_called()
    asyncio.run(run())


def test_native_exact_audio_accounting_oracle_if_built():
    from universal_userio.voice.agentcall_turn_stream_state import LegacyVoiceTurnStreamState
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_turn_stream_state"):pytest.skip("native stream state not built")
    reference=LegacyVoiceTurnStreamState(1.0);actual=native.voice_turn_stream_state(1.0)
    operations=[("add_audio",(.5,)),("add_audio",(.3,)),("take_audio",(.5,)),
        ("playback_started",(2.,.5)),("playback_finished",(2.3,)),("discard_current",()),
        ("take_audio",(.3,)),("discard_current",()),("close",())]
    for method,args in operations:
        getattr(reference,method)(*args);getattr(actual,method)(*args)
        for now in (1.,2.,2.2,2.4,10.):
            assert actual.coverage(now)==reference.coverage(now)
            for empty in (True,False):assert actual.quiet_due(now,1.,empty,empty)==reference.quiet_due(now,1.,empty,empty)
        assert actual.open==reference.open
