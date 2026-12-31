"""Actual owner question gateway custody with memory-only injected effects."""
import asyncio
import importlib
import json
import sys
import types
import uuid
from collections import deque
import pytest
from test_voice_engine_fast_agent import isolate_voice_engine
from universal_userio.voice import agentcall_question_call as gateway


class Registry:
    def __init__(self):self.pending={};self.finished=deque(maxlen=256);self.seq=0;self.log=[]
    def expects(self,call_id):return call_id in self.pending or call_id in self.finished
    def reserve(self,call_id):
        if self.expects(call_id):self.log.append(("duplicate",call_id));return None
        self.seq+=1;self.pending[call_id]=(self.seq,False);self.log.append(("reserve",call_id,self.seq));return self.seq
    def claim_attachment(self,call_id,token):
        if self.pending.get(call_id)!=(token,False):return False
        self.pending[call_id]=(token,True);self.log.append(("attach",call_id,token));return True
    def finish(self,call_id,token):
        row=self.pending.get(call_id)
        if row is None or row[0]!=token:return False
        self.pending.pop(call_id);self.finished.append(call_id);self.log.append(("finish",call_id,token));return True


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_question_custody=fn))
    try: gate=importlib.import_module("universal_userio.voice.agentcall_question_custody")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


class Writer:
    def __init__(self):self.lines=[];self.closed=0
    def write(self,line):self.lines.append(line)
    async def drain(self): pass
    def close(self):self.closed+=1
    async def wait_closed(self): pass
    def events(self):return [json.loads(line) for line in self.lines]


def make_calls(originate):
    settings=gateway.Settings(enabled=True,target_ref="fixture-owner",target="+19990000000",ring_seconds=.03)
    deps=gateway.Deps(originate=originate,synthesize=lambda _:pytest.fail("unexpected synthesis"),
        transcribe=lambda _:pytest.fail("unexpected recognition"),line_ready=lambda:True,clock=lambda:1.)
    return gateway.QuestionCalls(settings,deps,audio_port_of=lambda:9000)


def request(call_id):
    return {"call_id":call_id,"target_ref":"fixture-owner","not_after":10.}


@pytest.mark.parametrize("selected",[True,False])
def test_actual_duplicate_uuid_never_overwrites_or_redials(monkeypatch,selected):
    state=Registry()
    if selected:install_selected(monkeypatch,lambda:state)
    async def run():
        call_id=str(uuid.uuid4());entered=asyncio.Event();release=asyncio.Event();origins=[]
        async def originate(argv):
            origins.append(argv)
            if len(origins)==1:
                entered.set();await release.wait()
        calls=make_calls(originate);first,second,third=Writer(),Writer(),Writer()
        task=asyncio.create_task(calls.call(request(call_id),None,first))
        try:
            await entered.wait()
            await calls.call(request(call_id),None,second)
        finally:
            release.set();await task
        await calls.call(request(call_id),None,third)
        assert len(origins)==1
        assert first.events()==[{"event":"no_answer"}]
        assert second.events()==third.events()==[{"event":"refused","reason":"duplicate_call_id"}]
        assert calls.expects(call_id)
        late=Writer();await calls.attach(call_id,None,late)
        assert late.lines==[gateway.frame(gateway.HANGUP)] and late.closed==1
        if selected:assert state.log==[("reserve",call_id,1),("duplicate",call_id),("finish",call_id,1),("duplicate",call_id)]
    asyncio.run(run())


@pytest.mark.parametrize("cancelled",[False,True])
def test_attached_stream_closes_on_unknown_originate_or_cancellation(monkeypatch,cancelled):
    state=Registry();install_selected(monkeypatch,lambda:state)
    async def run():
        call_id=str(uuid.uuid4());audio,control=Writer(),Writer();attached=asyncio.Event();attach_task=None
        async def originate(argv):
            nonlocal attach_task
            attach_task=asyncio.create_task(calls.attach(call_id,None,audio))
            await asyncio.sleep(0)
            attached.set()
            if cancelled:await asyncio.Future()
            raise RuntimeError("fixture originate failed")
        calls=make_calls(originate)
        task=asyncio.create_task(calls.call(request(call_id),None,control))
        await attached.wait()
        if cancelled:
            task.cancel()
            with pytest.raises(asyncio.CancelledError):await task
        else:
            await task
            assert control.events()==[{"event":"unknown","reason":"originate_failed"}]
        try:
            assert audio.lines==[gateway.frame(gateway.HANGUP)] and audio.closed==1
            await asyncio.wait_for(attach_task,.2)
            assert calls.expects(call_id) and state.log==[("reserve",call_id,1),("attach",call_id,1),("finish",call_id,1)]
        finally:
            if not attach_task.done():attach_task.cancel()
            await asyncio.gather(attach_task,return_exceptions=True)
    asyncio.run(run())


def test_native_question_custody_exact_receipt_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_question_custody"):pytest.skip("native question custody not built")
    state=native.voice_question_custody()
    a=str(uuid.uuid4());token=state.reserve(a)
    assert state.expects(a) and state.reserve(a) is None
    assert not state.claim_attachment(a,token+1)
    assert state.claim_attachment(a,token) and not state.claim_attachment(a,token)
    assert not state.finish(a,token+1)
    assert state.finish(a,token) and not state.finish(a,token)
    assert state.expects(a) and state.reserve(a) is None
    for _ in range(256):
        b=str(uuid.uuid4());n=state.reserve(b);assert state.finish(b,n)
    assert not state.expects(a)
