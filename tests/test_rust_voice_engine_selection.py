"""Actual consumed-session engine startup; synthetic callbacks only."""
import asyncio
import importlib
import sys
import types
import pytest
from test_voice_engine_fast_agent import isolate_voice_engine,bridge
import test_voice_incoming_host_contract as host_fixture


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_engine_plan=fn))
    try: gate=importlib.import_module("universal_userio.voice.agentcall_engine_selection")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def reference(mode,prepared,guest,qa,incoming,context,session,fast_enabled,answer_gate,matrix,secretary):
    prompt=("guest" if guest else "qa" if qa else
            ("incoming_context" if incoming else "outgoing_context") if prepared and context else "default")
    fast=prepared and not guest and not qa and (session or mode in ("incoming","owner") and fast_enabled)
    access=fast and mode in ("incoming","owner")
    return (prompt,mode=="incoming" and not fast_enabled,fast,access,
            access and not answer_gate and not matrix,prepared and not guest and secretary)


def scenario(monkeypatch,mode,*,explicit=False,matrix=False,fast=True,secretary=False):
    access_calls=[];facts=[];factory_calls=[];turns=[]
    class Access:
        def read(self):return {"jobs":[],"wanted":False}
        def update(self,**kwargs):pass
        def close_state(self):pass
    class Code:
        active=False
        def event(self,*args):pass
    def create(policy,*,keypad):
        access_calls.append(keypad);return Access()
    monkeypatch.setitem(sys.modules,"agentcall_voice_access",types.SimpleNamespace(
        CallAccess=types.SimpleNamespace(create=create),CodeEntry=Code,load_policy=lambda:{}))
    monkeypatch.setenv("AGENTCALL_FAST_AGENT_ENABLED","1" if fast else "0")
    if secretary:monkeypatch.setenv("EXMANAGER_VOICE_URL","fixture")
    else:monkeypatch.delenv("EXMANAGER_VOICE_URL",raising=False)
    selected=types.SimpleNamespace(history=[])
    def brain_for_call(config,prepared,call_id,**kwargs):
        factory_calls.append((config.request_timeout,config.voice_request_timeout,kwargs))
        return selected
    monkeypatch.setitem(sys.modules,"agentcall_secretary_voice",types.SimpleNamespace(brain_for_call=brain_for_call))
    def owner_incidents():facts.append(True);return " fixture-facts"
    monkeypatch.setattr(bridge,"owner_incidents",owner_incidents)
    async def turn(*args,**kwargs):
        turns.append((args[4] is selected, args[5].config.system_prompt))
        return "Ответ."
    monkeypatch.setattr(bridge,"stream_voice_turn",turn)
    async def run():
        fixture=host_fixture.IncomingHostContract()
        try:
            events,*_,closed=await fixture.scenario(mode,host_prepared=True,explicit=explicit,matrix_inbound=matrix)
            assert closed and events[-1]["event"]=="ended"
        finally:
            for fn,args,kwargs in reversed(fixture._cleanups):fn(*args,**kwargs)
            fixture._cleanups.clear()
    asyncio.run(run())
    return access_calls,facts,factory_calls,turns


def test_actual_native_engine_plan_owner_guest_and_matrix(monkeypatch):
    seen=[]
    def plan(*args):seen.append(args);return reference(*args)
    install_selected(monkeypatch,plan)
    access,facts,factory,turns=scenario(monkeypatch,"incoming",secretary=True)
    assert access==[True] and facts==[] and len(factory)==1 and turns[0][0]
    assert factory[0][0]==factory[0][1]
    access,facts,factory,turns=scenario(monkeypatch,"incoming_guest",secretary=True)
    assert access==facts==factory==[] and not turns[0][0] and turns[0][1]==bridge.GUEST_SYSTEM_PROMPT
    access,facts,factory,turns=scenario(monkeypatch,"incoming",explicit=True,matrix=True)
    assert access==[False] and facts==factory==[] and not turns[0][0]
    access,facts,factory,turns=scenario(monkeypatch,"incoming",fast=False)
    assert access==factory==[] and facts==[True] and "fixture-facts" in turns[0][1]
    assert len(seen)==4


def test_missing_selected_engine_plan_refuses_before_factory_or_turn(monkeypatch):
    install_selected(monkeypatch,None)
    assert scenario(monkeypatch,"incoming",secretary=True)==([],[],[],[])


def test_native_exact_engine_plan_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_engine_plan"):pytest.skip("native engine plan not built")
    for mode in (None,"incoming","incoming_guest","owner","qa_incoming","recipient_bound","other"):
        for bits in range(1024):
            args=(mode,)+tuple(bool(bits & (1<<index)) for index in range(10))
            assert native.voice_engine_plan(*args)==reference(*args)
