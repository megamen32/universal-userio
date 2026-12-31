"""Actual serial STT controller with synthetic PCM and memory-only evidence."""
import asyncio
import sys
import types
from unittest.mock import patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


class TrackingState:
    def __init__(self):
        self.events=[]
        self.clear()
        self.utterance=self.evidence=0
    def clear(self):
        self.carry=b""
        self.ended=self.oldest=None
        self.seconds=0.
    def separate(self,at,size):
        if self.carry and at is not None and self.ended is not None and at-self.ended-size/16000>1.5:
            previous=self.carry
            self.clear()
            self.events.append(("separated",previous))
            return previous
        return None
    def append(self,pcm,at):
        self.carry+=pcm
        if at is not None:
            self.ended=at if self.ended is None else max(self.ended,at)
            self.oldest=at if self.oldest is None else min(self.oldest,at)
        self.events.append(("append",pcm,at))
        return self.carry
    def snapshot(self):
        return self.carry
    def elapsed(self,seconds):
        self.seconds+=seconds
    def saturated(self):
        return len(self.carry)>640000
    def next_utterance(self):
        self.utterance+=1
        self.events.append(("utterance",self.utterance))
        return self.utterance
    def take_recognized(self):
        result=self.ended,self.seconds,self.oldest
        self.clear()
        return result
    def next_evidence(self):
        number=self.evidence
        self.evidence+=1
        self.events.append(("evidence",number))
        return number


@pytest.fixture
def selected(monkeypatch):
    state=TrackingState()
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=lambda _:None,
        voice_recognition_state=lambda:state))
    return state


class Broker:
    def __init__(self):self.events=[]
    async def emit(self,event):self.events.append(event)


class Gate(asyncio.Event):
    def __init__(self):
        super().__init__()
        self.finishes=0
    def finish_utterance(self):
        self.finishes+=1


def technical(value):
    return bytes([value,0])*160


def test_actual_stt_carry_separation_provider_error_policy_and_evidence(selected,monkeypatch):
    bridge=fixtures.bridge
    a,b,c,d,e,f,g=(technical(i) for i in range(1,8))
    responses=iter(["","",RuntimeError("fixture"),"","Алло.","noise",""])
    provider=[];evidence=[];broker=Broker()
    def transcribe(pcm):
        provider.append(pcm)
        reply=next(responses)
        if isinstance(reply,Exception):raise reply
        return reply
    def retain(pcm,call_id,number):
        evidence.append((pcm,call_id,number))
        return f"fixture-{number}"
    monkeypatch.setattr(bridge,"retain_unrecognized_audio",retain)
    monkeypatch.setattr(bridge,"is_speech_for_us",lambda text,measure:text=="Алло.")
    async def run():
        q,out,gate=asyncio.Queue(),asyncio.Queue(),Gate()
        for pcm,at in [(a,1.0),(bytes(320),1.1),(b,1.2),(c,4.0),
                       (d,4.2),(e,4.3),(f,4.4),(g,4.5)]:
            q.put_nowait(bridge.CapturedPCM(pcm,at))
        q.put_nowait(None)
        pipeline=types.SimpleNamespace(transcribe=transcribe,is_digital_silence=lambda p:not any(p))
        await bridge.recognize_remote_audio(q,out,pipeline,broker,"fixture",{},gate)
        assert gate.is_set() and gate.finishes==8
        turn=out.get_nowait()
        assert turn=="Алло." and turn.ended_at==4.3 and turn.oldest_at==4.2 and turn.stt_seconds>=0
        assert out.get_nowait() is None
    asyncio.run(run())
    assert provider==[a,a+b,c,d,d+e,f,g]
    assert evidence==[(a+b,"fixture",0),(c,"fixture",1),(g,"fixture",2)]
    assert [row["incompleteReason"] for row in broker.events if row.get("event")=="error"]==[
        "separated_utterance","recognition_failed","call_closed"]
    assert [row["utteranceSeq"] for row in broker.events if row.get("event")=="transcript_final"]==[1]
    assert selected.events==[
        ("append",a,1.0),("append",b,1.2),("separated",a+b),("evidence",0),
        ("append",c,4.0),("evidence",1),("append",d,4.2),("append",e,4.3),
        ("utterance",1),("append",f,4.4),("append",g,4.5),("evidence",2)]


def test_cancellation_before_model_ready_retains_exact_carry_once(selected,monkeypatch):
    bridge=fixtures.bridge
    data=technical(8);evidence=[];broker=Broker()
    monkeypatch.setattr(bridge,"retain_unrecognized_audio",lambda pcm,call,n:evidence.append((pcm,call,n)) or "fixture")
    async def run():
        entered=asyncio.Event()
        class Ready:
            async def wait(self):
                entered.set()
                await asyncio.Future()
        q,out,gate=asyncio.Queue(),asyncio.Queue(),Gate()
        q.put_nowait(bridge.CapturedPCM(data,2.0))
        pipeline=types.SimpleNamespace(transcribe=lambda _:pytest.fail("provider before readiness"))
        task=asyncio.create_task(bridge.recognize_remote_audio(q,out,pipeline,broker,"fixture",{},gate,ready=Ready()))
        await entered.wait();task.cancel()
        with pytest.raises(asyncio.CancelledError):await task
        assert gate.finishes==1 and not gate.is_set()
    asyncio.run(run())
    assert evidence==[(data,"fixture",0)]
    assert broker.events[0]["incompleteReason"]=="cancelled"
    assert selected.events==[("append",data,2.0),("evidence",0)]


def test_saturated_uncertain_pcm_retained_without_retry(selected,monkeypatch):
    bridge=fixtures.bridge
    data=b"\x01\x00"*320001;evidence=[];provider=[];broker=Broker()
    monkeypatch.setattr(bridge,"retain_unrecognized_audio",lambda pcm,call,n:evidence.append((len(pcm),call,n)) or "fixture")
    async def run():
        q,out,gate=asyncio.Queue(),asyncio.Queue(),Gate()
        q.put_nowait(data)
        pipeline=types.SimpleNamespace(transcribe=lambda pcm:provider.append(len(pcm)) or "")
        with pytest.raises(RuntimeError,match="buffer saturated"):
            await bridge.recognize_remote_audio(q,out,pipeline,broker,"fixture",{},gate)
    asyncio.run(run())
    assert provider==[len(data)] and evidence==[(len(data),"fixture",0)]
    assert broker.events[0]["incompleteReason"]=="buffer_saturated"
    assert selected.events==[("append",data,None),("evidence",0)]


def test_missing_selected_state_refuses_before_provider(monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    bridge=fixtures.bridge
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=lambda _:None))
    async def run():
        q,out,gate=asyncio.Queue(),asyncio.Queue(),Gate()
        q.put_nowait(technical(9));q.put_nowait(None)
        with pytest.raises(CoreBindingError):
            await bridge.recognize_remote_audio(q,out,types.SimpleNamespace(
                transcribe=lambda _:pytest.fail("missing native state cannot call provider")),Broker(),"fixture",{},gate)
    asyncio.run(run())
