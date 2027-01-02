"""Actual private control listener transport custody; no provider processes."""
import asyncio
import json
import sys
from unittest.mock import AsyncMock, Mock, patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from test_rust_voice_gateway_lifecycle import selected_factory, TrackingLifecycle
from universal_userio.voice import matrix_call_answer_worker


def wire(action):
    reader=asyncio.StreamReader()
    reader.feed_data((json.dumps({"action":action,"call":{"max_seconds":30,
        "admission_id":"fixture","history_account_ref":"fixture"},"rtc_auth_url":"fixture"})+"\n").encode())
    reader.feed_eof()
    writer=AsyncMock();writer.write=Mock();writer.close=Mock()
    return reader,writer


def test_native_gate_refusal_precedes_actual_worker_start(monkeypatch):
    states=[]
    selected_factory(monkeypatch,states)
    monkeypatch.setitem(sys.modules,"matrix_call_answer_worker",matrix_call_answer_worker)
    monkeypatch.setattr(TrackingLifecycle,"acquire_transport",lambda self,kind:None,raising=False)
    controller=fixtures.bridge.CallController(fixtures.bridge.BackendConfig.from_environment(),{})
    async def run():
        with patch.object(matrix_call_answer_worker,"answer_incoming_call",new_callable=AsyncMock) as answer, \
             patch.object(fixtures.bridge.asyncio,"create_subprocess_exec",new_callable=AsyncMock) as spawn:
            for action in ("matrix_answer_transport","matrix_transport","telegram_transport"):
                reader,writer=wire(action)
                await controller.accept(reader,writer)
                assert "already active" in json.loads(writer.write.call_args.args[0])["error"]
            answer.assert_not_awaited();spawn.assert_not_awaited()
    asyncio.run(run())


def test_native_custody_held_through_cancel_and_worker_failure(monkeypatch):
    states=[]
    selected_factory(monkeypatch,states)
    monkeypatch.setitem(sys.modules,"matrix_call_answer_worker",matrix_call_answer_worker)
    gate=[]
    def acquire(self,kind):
        if gate:return None
        gate.append(kind);return 1
    def release(self,token):
        assert token==1 and gate
        gate.pop()
    monkeypatch.setattr(TrackingLifecycle,"acquire_transport",acquire,raising=False)
    monkeypatch.setattr(TrackingLifecycle,"release_transport",release,raising=False)
    controller=fixtures.bridge.CallController(fixtures.bridge.BackendConfig.from_environment(),{})
    async def run():
        began=asyncio.Event()
        async def hold(*a,**kw):
            began.set()
            await asyncio.Event().wait()
        with patch.object(matrix_call_answer_worker,"answer_incoming_call",side_effect=hold), \
             patch.object(fixtures.bridge.asyncio,"create_subprocess_exec",new_callable=AsyncMock) as spawn:
            reader,writer=wire("matrix_answer_transport")
            task=asyncio.create_task(controller.accept(reader,writer))
            await asyncio.wait_for(began.wait(),1)
            assert gate==["matrix_answer_transport"]
            for action in ("matrix_transport","telegram_transport"):
                await controller.accept(*wire(action))
            spawn.assert_not_awaited()
            task.cancel()
            with pytest.raises(asyncio.CancelledError):await task
            assert not gate and controller.active_admissions==0
        with patch.object(fixtures.bridge.asyncio,"create_subprocess_exec",new=AsyncMock(side_effect=RuntimeError("fixture failure"))):
            for action in ("telegram_transport","matrix_transport"):
                reader,writer=wire(action)
                await controller.accept(reader,writer)
                assert "fixture failure" in json.loads(writer.write.call_args.args[0])["error"]
                assert not gate
    asyncio.run(run())


def test_native_extension_custody_if_available():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_gateway_lifecycle"):pytest.skip("native lifecycle not built")
    lifecycle=native.voice_gateway_lifecycle()
    first=lifecycle.acquire_transport("matrix_answer_transport")
    assert type(first) is int and first>0
    assert lifecycle.acquire_transport("telegram_transport") is None
    with pytest.raises(RuntimeError):lifecycle.release_transport(first+1)
    assert lifecycle.maintenance("drain",0)==(True,0,0,0,False)
    lifecycle.release_transport(first)
    assert lifecycle.maintenance("status",0)==(True,0,0,0,True)
    lifecycle.maintenance("open",0)
    second=lifecycle.acquire_transport("telegram_transport")
    assert second!=first
    with pytest.raises(RuntimeError):lifecycle.release_transport(first)
    lifecycle.release_transport(second)
