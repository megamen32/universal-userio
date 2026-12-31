"""Actual consumed session lifecycle with synthetic original call fixture."""
import asyncio
import importlib
import sys
import types
import pytest
from test_voice_engine_fast_agent import isolate_voice_engine
import test_voice_incoming_host_contract as host_fixture


def legacy_policy(mode, prepared, qa, host, matrix, provider, dot):
    guest=mode in ("incoming_guest","qa_incoming") and not qa
    incoming=mode in ("incoming","incoming_guest") or qa
    host_answered=prepared and host and mode in ("incoming","incoming_guest")
    return (guest,incoming,host_answered,host_answered and not guest,
            mode in ("incoming","owner") and not provider and not qa and not matrix,
            host_answered and not qa and dot,host_answered and not provider)


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    # Other existing effects in the fixture retain explicit Python rollback;
    # only the actual selected session boundary is under test here.
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_session_policy=fn))
    try:
        policy=importlib.import_module("universal_userio.voice.agentcall_session_policy")
    except ModuleNotFoundError:
        return
    monkeypatch.setattr(policy,"configured_read_evaluator",lambda:evaluate)


def test_handle_call_consumes_native_policy_for_host_and_provider_callbacks(monkeypatch):
    calls=[]
    def decoder(*args):
        calls.append(args)
        return legacy_policy(*args)
    install_selected(monkeypatch,decoder)
    async def run():
        fixture=host_fixture.IncomingHostContract()
        try:
            for mode,host,explicit,matrix in (("incoming",True,False,False),
                    ("incoming_guest",True,False,False),("incoming",False,False,False),
                    ("incoming",True,True,True)):
                events,cli_answer,cli_hangup,answer,hangup,closed=await fixture.scenario(
                    mode,host_prepared=host,explicit=explicit,matrix_inbound=matrix)
                assert closed and events[-1]["event"]=="ended"
                assert cli_answer.await_count==int(not host and not explicit)
                assert cli_hangup.await_count==int(not host and not explicit)
                assert answer.await_count==hangup.await_count==int(explicit)
        finally:
            for call,args,kwargs in reversed(fixture._cleanups):call(*args,**kwargs)
            fixture._cleanups.clear()
    asyncio.run(run())
    assert calls==[("incoming",True,False,True,False,False,False),
                   ("incoming_guest",True,False,True,False,False,False),
                   ("incoming",True,False,False,False,False,False),
                   ("incoming",True,False,True,True,True,False)]


def test_native_policy_missing_refuses_before_sip_or_speech(monkeypatch):
    install_selected(monkeypatch,None)
    async def run():
        fixture=host_fixture.IncomingHostContract()
        try:
            events,cli_answer,cli_hangup,answer,_,closed=await fixture.scenario("incoming",host_prepared=True)
            assert closed and not any(e.get("event")=="transcript_final" for e in events)
            cli_answer.assert_not_awaited();answer.assert_not_awaited();cli_hangup.assert_not_awaited()
        finally:
            for call,args,kwargs in reversed(fixture._cleanups):call(*args,**kwargs)
            fixture._cleanups.clear()
    asyncio.run(run())

def test_native_session_policy_exact_fixture_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_session_policy"):pytest.skip("native policy not built")
    for mode in (None,"incoming","incoming_guest","owner","qa_incoming","other"):
        for bits in range(64):
            flags=tuple(bool(bits & (1<<index)) for index in range(6))
            assert native.voice_session_policy(mode,*flags)==legacy_policy(mode,*flags)
