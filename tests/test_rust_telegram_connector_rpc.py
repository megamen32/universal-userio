"""Actual Telegram worker RPC/update effects with synthetic in-memory connector."""
import asyncio
import importlib
import json
import sys
import types
from unittest.mock import AsyncMock, Mock
import pytest
from universal_userio import telegram_call_worker as worker


class Tracking:
    def __init__(self):self.pending=set();self.events=[];self.update=False
    def begin_rpc(self):self.pending.add("42");self.events.append("allocate");return "42"
    def accept_rpc(self,key):self.events.append(("accept",key));return key in self.pending
    def end_rpc(self,key):self.events.append(("retire",key));self.pending.discard(key)
    def begin_update(self):self.events.append("update");return None
    def end_update(self,token):self.events.append(("release",token))


def install_selected(monkeypatch, state):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,telegram_connector_rpc=lambda:state))
    try:gate=importlib.import_module("universal_userio.telegram_connector_rpc")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_native_request_receipt_controls_actual_future(monkeypatch):
    state=Tracking();install_selected(monkeypatch,state)
    async def run():
        reader=asyncio.StreamReader();events=[]
        monkeypatch.setattr(worker,"emit",events.append)
        rpc=worker.ConnectorRPC(reader)
        rpc.transport=types.SimpleNamespace(_fail=Mock(),ended=asyncio.Event())
        read=asyncio.create_task(rpc.read())
        invoked=asyncio.create_task(rpc.invoke("fixture.method",{}))
        while not events:await asyncio.sleep(0)
        observed=events[0]["request_id"]
        reader.feed_data((json.dumps({"type":"rpc_result","request_id":observed,"result":"fixture"})+"\n").encode())
        assert await asyncio.wait_for(invoked,1)=="fixture"
        read.cancel();await asyncio.gather(read,return_exceptions=True)
        assert observed=="42" and not rpc.pending
    asyncio.run(run())
    assert state.events==["allocate",("accept","42"),("retire","42")]


def test_emit_failure_releases_original_pending_slot(monkeypatch):
    def fail(_):raise RuntimeError("fixture disconnected")
    monkeypatch.setattr(worker,"emit",fail)
    async def run():
        rpc=worker.ConnectorRPC(asyncio.StreamReader())
        with pytest.raises(RuntimeError,match="fixture disconnected"):await rpc.invoke("fixture.method",{})
        assert not rpc.pending
    asyncio.run(run())


def test_native_update_refusal_precedes_actual_admission(monkeypatch):
    state=Tracking();install_selected(monkeypatch,state)
    async def run():
        reader=asyncio.StreamReader()
        admit=AsyncMock()
        rpc=worker.ConnectorRPC(reader)
        rpc.transport=types.SimpleNamespace(_fail=Mock(),admit_update=admit,ended=asyncio.Event())
        reader.feed_data(b'{"type":"telegram_update","update_id":"fixture","update":{}}\n')
        reader.feed_eof()
        await rpc.read()
        admit.assert_not_awaited()
        assert isinstance(rpc.transport._fail.call_args.args[0],BufferError)
    asyncio.run(run())
    assert state.events==["update"]


def test_selected_update_slot_does_not_block_independent_rpc_result(monkeypatch):
    state=Tracking()
    state.begin_update=lambda:17
    install_selected(monkeypatch,state)
    async def run():
        reader=asyncio.StreamReader();events=[]
        monkeypatch.setattr(worker,"emit",events.append)
        started=asyncio.Event();release=asyncio.Event()
        async def admit(_):
            started.set();await release.wait()
        rpc=worker.ConnectorRPC(reader)
        rpc.transport=types.SimpleNamespace(_fail=Mock(),admit_update=admit,ended=asyncio.Event())
        read=asyncio.create_task(rpc.read())
        reader.feed_data(b'{"type":"telegram_update","update_id":"fixture","update":{}}\n')
        await asyncio.wait_for(started.wait(),1)
        request=asyncio.create_task(rpc.invoke("fixture.method",{}))
        while not events:await asyncio.sleep(0)
        reader.feed_data(b'{"type":"rpc_result","request_id":"foreign","result":"wrong"}\n')
        reader.feed_data(b'{"type":"rpc_result","request_id":"42","result":"right"}\n')
        assert await asyncio.wait_for(request,1)=="right"
        assert not any(event.get("event")=="telegram_update_admitted" for event in events)
        release.set()
        while not any(event.get("event")=="telegram_update_admitted" for event in events):
            await asyncio.sleep(0)
        read.cancel();await asyncio.gather(read,return_exceptions=True)
        rpc.transport._fail.assert_not_called()
    asyncio.run(asyncio.wait_for(run(),3))
    assert ("release",17) in state.events and ("accept","foreign") not in state.events


def test_native_connector_state_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"telegram_connector_rpc"):pytest.skip("native RPC state not built")
    state=native.telegram_connector_rpc()
    assert [state.begin_rpc() for _ in range(64)]==[str(n) for n in range(1,65)]
    with pytest.raises(BufferError):state.begin_rpc()
    assert state.accept_rpc("1") and not state.accept_rpc("1")
    state.end_rpc("1")
    assert state.begin_rpc()=="65"
    previous=state.begin_update()
    assert state.begin_update() is None
    state.end_update(previous);current=state.begin_update()
    state.end_update(previous);assert state.begin_update() is None
    state.end_update(current);assert state.begin_update() is not None
