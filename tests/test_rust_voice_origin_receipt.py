"""Actual origin receipt and AudioSocket UUID consumption, synthetic callbacks only."""
import asyncio
from dataclasses import replace
import sys
import types
import uuid
from unittest.mock import AsyncMock, patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from test_rust_voice_prepared_registry import TrackingRegistry
from test_rust_voice_gateway_lifecycle import TrackingLifecycle


class OriginRegistry(TrackingRegistry):
    def __init__(self):
        super().__init__()
        self.watches={}
    def begin_origin(self,key):
        assert self.contains(key) and key not in self.watches
        self.watches[key]=[70,False]
        self.events.append(("begin_origin",key))
    def consume(self,key):
        entry=self.pop(key)
        if entry is not None and key in self.watches:
            self.watches[key][1]=True
        self.events.append(("consume",key))
        return entry
    def poll_origin(self,key):
        remaining,consumed=self.watches[key]
        self.events.append(("poll_origin",key))
        if consumed:return 1
        if not self.contains(key) or not remaining:return 2
        self.watches[key][0]-=1
        return 0
    def end_origin(self,key):
        self.events.append(("end_origin",key))
        self.watches.pop(key)


@pytest.fixture(params=["rust","python"])
def backend(request,monkeypatch):
    state=OriginRegistry()
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION",request.param)
    monkeypatch.setenv("AGENTCALL_STT_WARM_SECONDS","0")
    if request.param=="rust":
        def terminal_plan(reason, host_answered, explicit):
            # Real AudioSocket fixture exits before attaching any call authority.
            assert (reason, host_answered, explicit) == ("audio_socket_closed", None, False)
            return None, "none"
        monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=lambda _:None,
            voice_gateway_lifecycle=TrackingLifecycle,voice_prepared_registry=lambda:state,
            voice_terminal_plan=terminal_plan))
    return request.param,state


def scenario(backend,mode):
    bridge=fixtures.bridge
    selected,state=backend
    events=[];sleeps=[];calls=[]
    class Broker:
        async def emit(self,event):events.append(event)
    class Writer:
        def close(self):pass
        async def wait_closed(self):pass
    config=replace(bridge.BackendConfig.from_environment(),outbound_target="+12025550123",peer_account_ref="fixture")
    async def actual_consume(key):
        reader=asyncio.StreamReader()
        reader.feed_data(bridge.pack_audiosocket_frame(bridge.UUID_KIND,uuid.UUID(key).bytes))
        # Deliberately stop immediately after the genuine handle_call consume.
        # No model, recording, telephony or provider effects may run.
        with patch.object(bridge,"qa_test_admission",side_effect=RuntimeError("fixture stop after attach")), \
             patch.object(bridge,"request_asterisk_hangup",new=AsyncMock()):
            await controller.accept_audio(reader,Writer())
    async def originate(key):
        calls.append(key)
        if mode=="consume":
            await actual_consume(key)
        elif mode=="cleanup":
            controller.prepared_calls.pop(key)
        elif mode=="prune":
            with patch.object(bridge.time,"time",return_value=controller.prepared_calls[key].created_at+301):
                controller._prune()
    async def sleep(seconds):
        sleeps.append(seconds)
        if mode=="last_poll" and len(sleeps)==70:
            await actual_consume(calls[0])
    controller=bridge.CallController(config,generate_opening=lambda m,c:m,originate=originate,event_broker=Broker())
    pcm=bridge.SpeechPCM(b"\xe8\x03"*1600,8000,1.0)
    with patch.object(bridge,"load_wait_prompts",return_value=(("fixture",pcm),)), \
         patch.object(controller,"_synthesize_with_fallback",new=AsyncMock(return_value=pcm)), \
         patch.object(controller,"_render_greeting",return_value=pcm), \
         patch.object(bridge.asyncio,"sleep",side_effect=sleep):
        if mode in {"cleanup","prune","timeout"}:
            with pytest.raises(RuntimeError,match="originate produced no AudioSocket session"):
                asyncio.run(controller.prepare("Fixture",repeat=1))
        else:
            result=asyncio.run(controller.prepare("Fixture",repeat=1))
            assert result=={"ok":True,"receipt_id":calls[0],"call_id":calls[0]}
    assert len(calls)==1
    assert len(controller.prepared_calls)==0
    expected_sleeps=70 if mode in {"timeout","last_poll"} else 0
    assert sleeps==[1.0]*expected_sleeps
    if mode in {"consume","last_poll"}:
        assert any(event.get("event")=="ended" and event.get("callId")==calls[0] for event in events)
    if selected=="rust":
        assert ("begin_origin",calls[0]) in state.events
        assert ("end_origin",calls[0]) in state.events
        assert (("consume",calls[0]) in state.events)==(mode in {"consume","last_poll"})
        assert state.watches=={}


@pytest.mark.parametrize("mode",["consume","cleanup","prune","timeout","last_poll"])
def test_origin_receipt_distinguishes_actual_consumption_from_absence(backend,mode):
    scenario(backend,mode)
