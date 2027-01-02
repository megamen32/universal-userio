"""Actual terminal event sink failure must not strand the admitted call."""
import asyncio
import importlib
import sys
import types
import uuid
import pytest
from test_voice_engine_fast_agent import isolate_voice_engine,bridge


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_terminal_plan=fn))
    try: gate=importlib.import_module("universal_userio.voice.agentcall_terminal_effect")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


async def scenario(monkeypatch, host, explicit, fail_event, *, expect_error=None):
    # This fixture selects only the terminal companion. Earlier session policy
    # uses the real legacy implementation, not a partial native module stub.
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "python")
    monkeypatch.delenv(bridge.QA_TEST_SCOPE_ENV, raising=False)
    call_id=uuid.uuid4()
    log=[];events=[];policy_reached=[]
    class Writer:
        def close(self):log.append(("close",))
        async def wait_closed(self):log.append(("wait_closed",))
    class Broker:
        async def emit(self,event):
            events.append(event)
            if event["event"]=="ended":
                log.append(("ended",event["callId"]))
                if fail_event:raise RuntimeError("fixture event sink failed")
    async def explicit_hangup(value):log.append(("explicit",value))
    async def local_hangup(value):log.append(("local",value))
    monkeypatch.setattr(bridge,"request_asterisk_hangup",local_hangup)
    # Stop immediately after the actual retained session policy; never create
    # a recorder, recognizer, phone-key listener or provider.
    recording=importlib.import_module("universal_userio.voice.agentcall_recording_close")
    def refuse():
        policy_reached.append(True)
        raise RuntimeError("fixture before recording")
    monkeypatch.setattr(recording,"create_recording_close",refuse)
    prepared=bridge.PreparedCall("fixture",b"","fixture",b"","",{"call_mode":"incoming_guest"},0,
        account_ref="fixture-account",peer_ref="fixture-peer",host_answered_incoming=bool(host))
    # No scoped QA promotion is authorized by this synthetic ordinary guest.
    assert bridge.qa_guest_promotion(prepared)=={"allowed":False,"reason":"qa_scope_missing"}
    frame=(bridge.UUID_KIND,call_id.bytes) if host is not None else (0,b"")
    kwargs=dict(hangup=explicit_hangup if explicit else None,first_frame=frame)
    if expect_error:
        with pytest.raises(expect_error, match="fixture event sink failed" if fail_event else None):
            await bridge.handle_call(None,Writer(),Broker(),bridge.BackendConfig.from_environment(),
                                     {str(call_id):prepared},**kwargs)
    else:
        await bridge.handle_call(None,Writer(),Broker(),bridge.BackendConfig.from_environment(),
                                 {str(call_id):prepared},**kwargs)
    assert policy_reached==([True] if host is not None else [])
    actual_call_id=events[-1]["callId"]
    if host is not None:assert actual_call_id==str(call_id)
    return log,events,actual_call_id


@pytest.mark.parametrize("host,explicit,action",[(True,False,"none"),(False,False,"local"),(True,True,"explicit"),(None,False,"none"),(None,True,"explicit")])
def test_native_terminal_event_failure_still_closes_exact_original_callback(monkeypatch,host,explicit,action):
    seen=[]
    def plan(reason,proved,callback):
        seen.append((reason,proved,callback))
        return (None,action)
    install_selected(monkeypatch,plan)
    log,events,call_id=asyncio.run(scenario(monkeypatch,host,explicit,True,expect_error=RuntimeError))
    assert seen==[("audio_socket_closed",host,explicit)]
    expected=[("ended",call_id),("close",),("wait_closed",)]
    if action!="none":expected.append((action,call_id))
    assert log==expected
    assert [event["event"] for event in events]==["error","ended"]


def test_legacy_terminal_event_failure_still_closes(monkeypatch):
    log,events,call_id=asyncio.run(scenario(monkeypatch,False,False,True,expect_error=RuntimeError))
    assert log==[("ended",call_id),("close",),("wait_closed",),("local",call_id)]


def test_missing_native_terminal_plan_still_closes_original_transport(monkeypatch):
    install_selected(monkeypatch,None)
    log,events,call_id=asyncio.run(scenario(monkeypatch,True,True,False,expect_error=ValueError))
    assert log==[("close",),("wait_closed",),("explicit",call_id)]
    assert [event["event"] for event in events]==["error"]


def test_native_terminal_plan_exact_legacy_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_terminal_plan"):pytest.skip("native terminal plan not built")
    from universal_userio.voice.agentcall_terminal_effect import legacy_terminal_plan
    for reason in ("audio_socket_closed","caller_hung_up","no_recognized_speech_timeout","outgoing_quiet_timeout"):
        for host in (None,True,False):
            for explicit in (True,False):
                assert native.voice_terminal_plan(reason,host,explicit)==legacy_terminal_plan(reason,host,explicit)
