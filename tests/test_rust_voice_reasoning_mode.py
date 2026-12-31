"""Actual owner call mode switch; no provider/model/audio effects."""
import asyncio
import importlib
import sys
import types
import pytest
import test_voice_incoming_host_contract as host_fixture
from test_voice_engine_fast_agent import isolate_voice_engine,bridge


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_reasoning_mode=fn))
    try: gate=importlib.import_module("universal_userio.voice.agentcall_reasoning_mode")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def scenario(monkeypatch, mode, text):
    delivered=[]
    async def recognize(_,recognized,*args,**kwargs):
        await recognized.put(text)
        await recognized.put(None)
    async def turn(*args,**kwargs):
        delivered.append((args[3],kwargs["fixed_answer"],args[4].config.llm_reasoning_effort,args[5].config.llm_reasoning_effort))
        return "Ответ."
    monkeypatch.setattr(bridge,"recognize_remote_audio",recognize)
    monkeypatch.setattr(bridge,"stream_voice_turn",turn)
    async def run():
        fixture=host_fixture.IncomingHostContract()
        try:
            events,*_=await fixture.scenario(mode,host_prepared=True)
            assert events[-1]["event"]=="ended"
        finally:
            for fn,args,kwargs in reversed(fixture._cleanups):fn(*args,**kwargs)
            fixture._cleanups.clear()
    asyncio.run(run())
    return delivered


def test_owner_mode_switch_native_changes_actual_configs(monkeypatch):
    seen=[]
    def native(text,effort):
        seen.append((text,effort))
        return ("deep","Включил глубокий режим.")
    install_selected(monkeypatch,native)
    assert scenario(monkeypatch,"incoming","Включи размышления")==[("Включи размышления","Включил глубокий режим.","high","high")]
    assert seen==[("Включи размышления","low")]


def test_guest_never_calls_owner_mode_native(monkeypatch):
    def native(*args):raise AssertionError("guest must not receive owner mode authority")
    install_selected(monkeypatch,native)
    assert scenario(monkeypatch,"incoming_guest","Включи размышления")==[("Включи размышления","","low","low")]


def test_missing_selected_mode_refuses_before_turn(monkeypatch):
    install_selected(monkeypatch,None)
    assert scenario(monkeypatch,"incoming","Включи размышления")==[]


def test_native_exact_legacy_phrase_oracle_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_reasoning_mode"):pytest.skip("native mode not built")
    from universal_userio.voice.agentcall_reasoning_mode import legacy_reasoning_decision
    for effort in ("low","high","max"):
        for text in ("ВКЛЮЧИ РАЗМЫШЛЕНИЯ","Ну, давай включите глубокие размышления, пожалуйста!",
                     "выключи размышление","отключите глубокое размышление",
                     "не включи размышления","скажи включи размышления","включи размышления сейчас",
                     "я спрашивал у вас сейчас включены ли размышления или нет",
                     "размышление сейчас выключено","у тебя размышления выключены",
                     "выключены ли размышления","размышление включено или нет",
                     "включиABCразмышление","ᲀключи размышления","размышления включены сейчас",""):
            assert native.voice_reasoning_mode(text,effort)==legacy_reasoning_decision(text,effort)
