"""Selected ordinary call consumes coalesced recognition receipts, synthetic only."""
import asyncio
import importlib
import sys
import types
from unittest.mock import AsyncMock
import pytest
import test_voice_incoming_host_contract as host_fixture
from test_voice_engine_fast_agent import isolate_voice_engine, bridge


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_recognition_batch=fn))
    try: gate=importlib.import_module("universal_userio.voice.agentcall_recognition_batch")
    except ModuleNotFoundError: return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def scenario(monkeypatch):
    delivered=[]
    async def recognize(_,recognized,*args,**kwargs):
        first=bridge.RecognizedSpeech("Первый",8.,.25,4.)
        first.rough=True
        second=bridge.RecognizedSpeech("Второй",6.,.5,2.)
        for value in (first,second,None,"не после конца"):
            await recognized.put(value)
    async def turn(*args,**kwargs):
        delivered.append((args[3],kwargs["caller_timing"]))
        return "Ответ."
    monkeypatch.setattr(bridge,"recognize_remote_audio",recognize)
    monkeypatch.setattr(bridge,"stream_voice_turn",turn)
    async def run():
        fixture=host_fixture.IncomingHostContract()
        try:
            events,*_=await fixture.scenario("incoming",host_prepared=True)
            assert events[-1]["event"]=="ended"
        finally:
            for fn,args,kwargs in reversed(fixture._cleanups):fn(*args,**kwargs)
            fixture._cleanups.clear()
    asyncio.run(run())
    return delivered


def test_actual_call_native_batch_through_terminal(monkeypatch):
    seen=[]
    def native(rows):
        seen.extend(rows)
        return ("Первый\nВторой",8.,2.,.75,True)
    install_selected(monkeypatch,native)
    assert scenario(monkeypatch)==[("Первый\nВторой",{"ended_at":8.,"oldest_at":2.,"stt_seconds":.75})]
    assert seen==[("Первый",8.,4.,.25,True),("Второй",6.,2.,.5,False)]


def test_missing_native_batch_never_submits_caller_turn(monkeypatch):
    install_selected(monkeypatch,None)
    assert scenario(monkeypatch)==[]


def test_native_exact_batch_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_recognition_batch"):pytest.skip("native batch not built")
    assert native.voice_recognition_batch([("Первый",8.,4.,.25,True),("Второй",6.,2.,.5,False)])==("Первый\nВторой",8.,2.,.75,True)
    assert native.voice_recognition_batch([("A",8.,None,0.,False),("B",6.,None,0.,False)])==("A\nB",8.,6.,0.,False)
    assert native.voice_recognition_batch([("A",None,None,0.,False)])==("A",None,None,0.,False)
    with pytest.raises(ValueError):native.voice_recognition_batch([])
