"""Actual persistent SDK worker / TurnProcess with synthetic in-memory pipes."""
import importlib
import json
import queue
import sys
import threading
import types
from concurrent.futures import ThreadPoolExecutor
import pytest
from universal_userio.voice import agentcall_fast_agent_worker as worker


class Process:
    def __init__(self):
        self.lines=queue.Queue();self.sent=[];self.closed=False;self.hold=False;self.wrong=False
        self.started=threading.Event()
        outer=self
        class Input:
            def write(self,line):
                data=json.loads(line);outer.sent.append(data)
                if "turn" not in data:outer.respond({"event":"ready"})
                else:
                    outer.started.set()
                    if not outer.hold:outer.respond({"event":"result","turn":"foreign" if outer.wrong else data["turn"],"answer":"fixture"})
            def flush(self):pass
            def close(self):outer.closed=True;outer.lines.put("")
        class Output:
            def readline(self,size):return outer.lines.get()
            def close(self):pass
        self.stdin,self.stdout=Input(),Output()
    def respond(self,value):self.lines.put(json.dumps(value)+"\n")
    def poll(self):return 0 if self.closed else None
    def wait(self,timeout):return 0


def fixture(monkeypatch,process=None):
    process=process or Process()
    monkeypatch.setattr(worker,"take_worker",lambda *a,**k:process)
    return process,worker.VoiceWorker("fixture",{},env={},cwd="fixture",timeout=1)


def test_same_turn_never_dispatches_again_across_turn_objects(monkeypatch):
    process,sdk=fixture(monkeypatch)
    try:
        assert worker.TurnProcess(sdk,{"turn":"fixture"}).communicate(1)[0]=="fixture"
        with pytest.raises(RuntimeError):worker.TurnProcess(sdk,{"turn":"fixture"}).communicate(1)
        assert [x["turn"] for x in process.sent if "turn" in x]==["fixture"]
    finally:sdk.close()


def test_unknown_receipt_poisons_worker_before_next_turn(monkeypatch):
    process,sdk=fixture(monkeypatch);process.wrong=True
    try:
        with pytest.raises(RuntimeError):worker.TurnProcess(sdk,{"turn":"first"}).communicate(1)
        process.wrong=False
        with pytest.raises(RuntimeError):worker.TurnProcess(sdk,{"turn":"second"}).communicate(1)
        assert [x["turn"] for x in process.sent if "turn" in x]==["first"]
    finally:sdk.close()


def test_active_turn_excludes_second_dispatch(monkeypatch):
    process,sdk=fixture(monkeypatch);process.hold=True
    with ThreadPoolExecutor(max_workers=1) as pool:
        first=pool.submit(worker.TurnProcess(sdk,{"turn":"first"}).communicate,1)
        assert process.started.wait(1)
        try:
            with pytest.raises(RuntimeError):worker.TurnProcess(sdk,{"turn":"second"}).communicate(.02)
        finally:process.respond({"event":"result","turn":"first","answer":"fixture"})
        try:
            assert first.result(2)[0]=="fixture"
            assert [x["turn"] for x in process.sent if "turn" in x]==["first"]
        finally:sdk.close()


def test_selected_turn_refusal_before_send(monkeypatch):
    class State:
        usable=True
        def ready(self,event):return event=="ready"
        def begin_turn(self,turn):return False
        def close(self):self.usable=False
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_sdk_turn_lifecycle=State))
    try:gate=importlib.import_module("universal_userio.voice.agentcall_sdk_turn_lifecycle")
    except ModuleNotFoundError:gate=None
    if gate is not None:monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)
    process,sdk=fixture(monkeypatch)
    try:
        with pytest.raises(RuntimeError):worker.TurnProcess(sdk,{"turn":"fixture"}).communicate(1)
        assert len(process.sent)==1  # only boot, no actual turn
    finally:sdk.close()
