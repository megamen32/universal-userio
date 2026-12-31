"""Actual private voice event boundary; memory-only readers/writers."""
import asyncio
import importlib
import json
import sys
import types
from pathlib import Path
import pytest
from test_voice_engine_fast_agent import isolate_voice_engine,bridge


class Registry:
    def __init__(self):self.next=0;self.tokens=set();self.log=[]
    def subscribe(self):
        self.next+=1;self.tokens.add(self.next);self.log.append(("subscribe",self.next));return self.next
    def snapshot(self):
        result=sorted(self.tokens);self.log.append(("snapshot",tuple(result)));return result
    def retire(self,token):
        had=token in self.tokens;self.tokens.discard(token);self.log.append(("retire",token,had));return had


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_event_subscribers=fn))
    try: gate=importlib.import_module("universal_userio.voice.agentcall_event_subscribers")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


class Reader:
    def __init__(self,name,method="events"):
        self.name=name;self.method=method;self.closed=asyncio.Event()
    async def readline(self):
        return json.dumps({"method":self.method,"id":{"fixture":self.name}}).encode()+b"\n"
    async def read(self):await self.closed.wait()


class Writer:
    def __init__(self,block=False):
        self.lines=[];self.entered=asyncio.Event();self.release=asyncio.Event();self.closed=False;self.block=block
    def write(self,line):self.lines.append(json.loads(line))
    async def drain(self):
        if self.block and len(self.lines)==2:
            self.entered.set()
            await self.release.wait()
    def close(self):self.closed=True
    async def wait_closed(self):pass


async def race():
    broker=bridge.EventBroker(Path("fixture.sock"));tasks=[];readers=[];writers=[]
    async def subscribe(name,block=False):
        reader,writer=Reader(name),Writer(block)
        readers.append(reader);writers.append(writer)
        tasks.append(asyncio.create_task(broker.accept(reader,writer)))
        await asyncio.sleep(0)
        assert writer.lines==[{"id":{"fixture":name},"result":{"subscribed":True}}]
        return reader,writer
    a,aw=await subscribe("a",True)
    _,bw=await subscribe("b")
    first={"event":"active","callId":"fixture","at":1.0}
    second={"event":"ended","callId":"fixture","at":2.0}
    task=asyncio.create_task(broker.emit(first))
    try:
        await asyncio.wait_for(aw.entered.wait(),1)
        a.closed.set();await tasks[0]
        _,cw=await subscribe("c")
        _,dw=await subscribe("d")
        aw.release.set()
        await asyncio.wait_for(task,1)
        assert bw.lines[1:]==[{"event":first}]
        assert cw.lines[1:]==dw.lines[1:]==[]
        await broker.emit(second)
        assert bw.lines[1:]==[{"event":first},{"event":second}]
        assert cw.lines[1:]==dw.lines[1:]==[{"event":second}]
    finally:
        aw.release.set()
        for reader in readers:reader.closed.set()
        await asyncio.gather(task,*tasks,return_exceptions=True)
    assert all(writer.closed for writer in writers)


def test_native_actual_subscriber_race_retains_other_client(monkeypatch):
    state=Registry();install_selected(monkeypatch,lambda:state)
    asyncio.run(race())
    assert state.log[:6]==[("subscribe",1),("subscribe",2),("snapshot",(1,2)),("retire",1,True),("subscribe",3),("subscribe",4)]
    assert ("snapshot",(2,3,4)) in state.log and not state.tokens


def test_native_missing_no_subscription_ack(monkeypatch):
    install_selected(monkeypatch,None)
    async def run():
        broker=bridge.EventBroker(Path("fixture.sock"))
        reader,writer=Reader("a"),Writer();reader.closed.set()
        await broker.accept(reader,writer)
        assert writer.closed and writer.lines==[]
    asyncio.run(run())


def test_legacy_actual_subscriber_race_retains_other_client():
    asyncio.run(race())


def test_native_exact_subscriber_receipts_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_event_subscribers"):pytest.skip("native subscriber state not built")
    state=native.voice_event_subscribers()
    a,b=state.subscribe(),state.subscribe()
    assert a!=b and state.snapshot()==[a,b]
    assert state.retire(a) and not state.retire(a)
    c=state.subscribe()
    assert c>a and c>b and state.snapshot()==[b,c]
    assert not state.retire(a) and state.snapshot()==[b,c]
