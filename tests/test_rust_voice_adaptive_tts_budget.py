"""Actual streaming TTS queue with synthetic text and fake PCM, no real audio."""
import asyncio
import importlib
import sys
import threading
import types
from unittest.mock import AsyncMock,Mock
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


class Tracking:
    def __init__(self):self.observed=[];self.targets=[];self.joins=[]
    def observe(self,characters,duration,render):self.observed.append((characters,duration,render))
    def may_coalesce(self,progress):return bool(self.observed) and not progress
    def target_chars(self,coverage):self.targets.append(coverage);return 480
    def can_merge(self,current,following,progress):
        self.joins.append((current,following,progress))
        return not progress and current+1+following<=480


def install_selected(monkeypatch, factory):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_speech_chunk_budget=factory))
    try:gate=importlib.import_module("universal_userio.voice.agentcall_speech_chunk_budget")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_native_adaptive_budget_controls_actual_synthesis_queue(monkeypatch):
    state=Tracking();install_selected(monkeypatch,lambda:state)
    bridge=fixtures.bridge
    async def run():
        emitted=threading.Event();requests=[];events=[]
        texts=["Первая отдельная фраза.","Следующая достаточно длинная фраза.","Ещё одна достаточно длинная фраза.",
               bridge.SpokenProgress("Проверяю данные."),"Последняя достаточно длинная фраза.","Финальная достаточно длинная фраза."]
        class Brain:
            config=types.SimpleNamespace(fast_agent_timeout=1)
            def reply_stream(self,_,on_phrase):
                for phrase in texts:on_phrase(phrase)
                emitted.set()
                return "fixture answer"
        class Speech:
            config=types.SimpleNamespace(speech_speed=1.0)
            async def _synthesize_with_fallback(self,phrase):
                requests.append(phrase)
                if len(requests)==1:assert await asyncio.to_thread(emitted.wait,1)
                return bridge.SpeechPCM(bytes(320),8000,applied_speed=1.0)
        class Broker:
            async def emit(self,event):events.append(event)
        async def send(writer,chunks,hung_up,stop=None,**kwargs):
            if callback:=kwargs.get("on_first_pcm"):callback()
        monkeypatch.setattr(bridge,"send_pcm_stream",send)
        answer=await asyncio.wait_for(bridge.stream_voice_turn(object(),Broker(),"fixture","fixture",
            Brain(),Speech(),asyncio.Event(),asyncio.Event(),peer_fields={}),3)
        assert answer=="fixture answer"
        expected=[texts[0],texts[1]+" "+texts[2],texts[3],texts[4]+" "+texts[5]]
        assert requests==expected
        assert [event["text"] for event in events]==expected
        assert events[2]["phase"]=="progress"
    asyncio.run(run())
    assert len(state.observed)==4 and state.targets
    assert any(progress for _,_,progress in state.joins)


def test_missing_native_budget_refuses_before_model_or_synthesis(monkeypatch):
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


def test_native_exact_budget_oracle_if_built():
    from universal_userio.voice.agentcall_speech_chunk_budget import LegacySpeechChunkBudget
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_speech_chunk_budget"):pytest.skip("native budget not built")
    reference=LegacySpeechChunkBudget();actual=native.voice_speech_chunk_budget()
    for observation in ((1,.001,0.),(100,2.,.5),(35,.02,.3),(480,10.,3.)):
        for progress in (True,False):assert actual.may_coalesce(progress)==reference.may_coalesce(progress)
        actual.observe(*observation);reference.observe(*observation)
        for coverage in (0.,.01,.5,1.25,10.,300.):
            assert actual.target_chars(coverage)==reference.target_chars(coverage)
    for current,following in ((239,240),(240,240),(1,1),(480,0)):
        for progress in (False,True):assert actual.can_merge(current,following,progress)==reference.can_merge(current,following,progress)
