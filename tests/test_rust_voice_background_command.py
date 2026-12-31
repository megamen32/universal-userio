"""Actual background voice command poll and retained per-call queue; synthetic."""
import asyncio
import fcntl
import importlib
import os
import sys
import types
from unittest.mock import Mock
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from universal_userio.voice.agentcall_voice_access import CallAccess


OLD={"id":"fixture-old","heard":"fixture old"}
NEW={"id":"fixture-new","heard":"fixture new"}


def state(tmp_path):
    path=tmp_path/"voice-access-fixture.json"
    access=CallAccess(path)
    access.write({"jobs":[OLD],"turn":0})
    return access


def test_background_changed_head_never_removes_or_notifies_unrelated_job(monkeypatch,tmp_path):
    access=state(tmp_path);notices=[];checked=[]
    def check(job):
        checked.append(job)
        if job==OLD:
            access.update(jobs=[NEW])
            return "old result"
        return "new result"
    brain=types.SimpleNamespace(access=access,check_command=check,close=Mock())
    monkeypatch.setattr(fixtures.bridge,"send_notice",lambda title,body:notices.append((title,body)))
    asyncio.run(fixtures.bridge.finish_commands(brain,limit=.1,every=0))
    assert checked==[OLD,NEW]
    assert notices==[("Итог команды со звонка","new result\n\nПросьба: fixture new")]
    brain.close.assert_called_once();assert not access.path.exists()


def test_selected_completion_refusal_preserves_original_queue_and_no_false_notice(monkeypatch,tmp_path):
    access=state(tmp_path);notices=[];seen=[]
    def complete(jobs,expected):
        seen.append((jobs,expected))
        lock=os.open(str(access.path)+".lock",os.O_RDWR)
        try:
            with pytest.raises(BlockingIOError):fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        finally:os.close(lock)
        return None
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,
        voice_command_queue_append=lambda jobs,job:[*jobs,job][-5:],voice_command_queue_complete=complete))
    try:gate=importlib.import_module("universal_userio.voice.agentcall_command_queue")
    except ModuleNotFoundError:gate=None
    if gate is not None:monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)
    brain=types.SimpleNamespace(access=access,check_command=Mock(return_value="fixture result"),close=Mock())
    monkeypatch.setattr(fixtures.bridge,"send_notice",lambda title,body:notices.append((title,body)))
    asyncio.run(fixtures.bridge.finish_commands(brain,limit=.01,every=.02))
    assert seen==[([OLD],OLD)]
    assert not any(title=="Итог команды со звонка" for title,body in notices)
    assert brain.check_command.call_count==1 and not access.path.exists()


def test_actual_sdk_append_retains_last_five_under_same_private_lock(monkeypatch,tmp_path):
    access=state(tmp_path);seen=[]
    def append(jobs,job):
        lock=os.open(str(access.path)+".lock",os.O_RDWR)
        try:
            with pytest.raises(BlockingIOError):fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
        finally:os.close(lock)
        seen.append(job)
        return (jobs+[job])[-5:]
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,
        voice_command_queue_append=append,voice_command_queue_complete=lambda jobs,job:None))
    gate=importlib.import_module("universal_userio.voice.agentcall_command_queue")
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)
    sdk=CallAccess(access.path)
    for n in range(6):sdk.add_job({"id":str(n),"heard":"fixture"})
    assert len(seen)==6 and [job["id"] for job in access.read()["jobs"]]==["1","2","3","4","5"]
    access.close_state();assert not access.lock_path.exists()


def test_native_exact_queue_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_command_queue_append"):pytest.skip("native queue not built")
    jobs=[]
    for n in range(6):jobs=native.voice_command_queue_append(jobs,{"id":str(n),"heard":"fixture"})
    assert [job["id"] for job in jobs]==["1","2","3","4","5"]
    assert native.voice_command_queue_complete(jobs,{"id":"1","heard":"different"}) is None
    assert native.voice_command_queue_complete(jobs,{"id":"1","heard":"fixture"})==jobs[1:]
