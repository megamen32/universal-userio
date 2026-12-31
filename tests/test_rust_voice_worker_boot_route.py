"""Actual FastAgent startup cache scope; fake local worker only."""
import importlib
import sys
import types
from dataclasses import replace
from pathlib import Path
import pytest
from test_voice_engine_fast_agent import isolate_voice_engine,bridge


class RouteState:
    def __init__(self):self.current=None;self.remembered=[];self.clears=0
    def matches(self,signature):return self.current==signature
    def remember(self,signature):
        self.current=signature;self.remembered.append((signature[-2],signature[-1]))
    def clear(self):self.current=None;self.clears+=1


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_worker_boot_route=fn))
    try: gate=importlib.import_module("universal_userio.voice.agentcall_worker_boot_route")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def make_brain(tmp_path,monkeypatch):
    worker=importlib.import_module("agentcall_fast_agent_worker")
    booted=[];closed=[];contexts=[]
    class Worker:
        alive=True
        def __init__(self,_python,boot,**kwargs):
            scope=boot["own_server_only"];booted.append(scope)
            if len(booted)==1 and not scope:raise RuntimeError("fixture full startup unavailable")
            self.scope=scope
        def close(self):
            self.alive=False;closed.append(self.scope)
    monkeypatch.setattr(worker,"VoiceWorker",Worker)
    monkeypatch.setattr(bridge,"worker_python",lambda _:"fixture-python")
    monkeypatch.setattr(bridge,"worker_environment",lambda _:{"PYTHONPATH":"fixture"})
    config=replace(bridge.BackendConfig.from_environment(),fast_agent_home=str(tmp_path),
                   fast_agent_provider_chain_enabled=False,llm_reasoning_effort="low",llm_api_key="fixture")
    brain=bridge.FastAgentIncidentBrain(config,{},"")
    def context(_):
        path=tmp_path/"context.json";path.write_text("{}");contexts.append(path);return path
    monkeypatch.setattr(brain,"_write_context",context)
    return brain,booted,closed,contexts


@pytest.mark.parametrize("selected",[True,False])
def test_actual_reduced_fallback_worker_not_reused_for_later_full_turn(tmp_path,monkeypatch,selected):
    state=RouteState()
    if selected:install_selected(monkeypatch,lambda:state)
    brain,booted,closed,contexts=make_brain(tmp_path,monkeypatch)
    route=("fixture-model","http://fixture.invalid","fixture-key")
    try:
        # Same actual reply startup sequence: failed full then scoped fallback;
        # the next full caller turn must attempt the original full scope.
        with pytest.raises(RuntimeError):brain._ensure_worker(route)
        reduced=brain._ensure_worker(route,own_server_only=True)
        assert brain._ensure_worker(route,own_server_only=True) is reduced
        full=brain._ensure_worker(route)
        assert full is not reduced and full.scope is False
        assert brain._ensure_worker(route) is full
        assert booted==[False,True,False] and closed==[True]
        if selected:assert state.remembered==[(True,False),(False,False)]
    finally:brain.close()
    assert closed==[True,False] and all(not path.exists() for path in contexts)


def test_missing_selected_boot_route_refuses_before_worker_start(tmp_path,monkeypatch):
    install_selected(monkeypatch,None)
    brain,booted,closed,contexts=make_brain(tmp_path,monkeypatch)
    try:
        with pytest.raises(ValueError):brain._ensure_worker(("fixture","http://fixture.invalid","fixture"))
        assert booted==contexts==[]
    finally:brain.close()


def test_native_exact_worker_route_if_built():
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_worker_boot_route"):pytest.skip("native boot route not built")
    state=native.voice_worker_boot_route()
    route=("m","http://fixture.invalid","synthetic-digest","low",True,False)
    assert not state.matches(route)
    state.remember(route);assert state.matches(route)
    assert not state.matches((*route[:4],False,False))
    assert not state.matches((*route[:5],True))
    assert not state.matches((*route[:3],"high",*route[4:]))
    state.clear();assert not state.matches(route)
