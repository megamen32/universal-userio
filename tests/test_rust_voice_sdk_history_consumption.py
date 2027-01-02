"""Actual persistent parent reply history merge; fake SDK only."""
import importlib
import json
import os
import subprocess
import sys
import types
from pathlib import Path
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine

OLD={"role":"user","content":[{"type":"text","text":"fixture old receipt"}]}
NEW={"role":"user","content":[{"type":"text","text":"fixture new receipt"}]}


def install_selected(monkeypatch,reader):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_sdk_history_read=reader))
    try:gate=importlib.import_module("universal_userio.voice.agentcall_sdk_history")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def parent(monkeypatch,fixture,write,fail=False):
    brain=fixture.brain(runner=subprocess.run)
    brain.messages=[OLD]
    monkeypatch.setattr(brain,"_provider_route",lambda:("fixture-model","http://fixture.invalid","fixture-key"))
    monkeypatch.setattr(brain,"_incoming_snapshot",lambda _:None)
    monkeypatch.setattr(brain,"_status_prompt",lambda *a:None)
    brain._worker_context=fixture.root/"worker-context.json"
    monkeypatch.setattr(brain,"_ensure_worker",lambda *a,**k:object())
    def fake_run(command,*,process,**kwargs):
        write(Path(process.request["result"]))
        return subprocess.CompletedProcess(command,1 if fail else 0,stdout="fixture answer",stderr="fixture error" if fail else ""),0
    monkeypatch.setattr(brain,"_run_stream_cli",fake_run)
    return brain


def test_actual_unknown_turn_preserves_only_valid_native_export(monkeypatch):
    fixture=fixtures.ProviderFallbackRegressionTests();fixture.setUp()
    seen=[]
    def reader(fd):
        assert os.fstat(fd.fileno()).st_mode & 0o077==0
        data=os.pread(fd.fileno(),10000,0);seen.append(data);return data
    install_selected(monkeypatch,reader)
    try:
        brain=parent(monkeypatch,fixture,lambda path:path.write_text(json.dumps({"messages":[OLD,NEW]})),fail=True)
        with pytest.raises(RuntimeError):brain.reply("fixture",on_phrase=lambda _:None)
        assert brain.messages==[OLD,NEW]
        assert len(seen)==1 and json.loads(seen[0])["messages"]==[OLD,NEW]
    finally:fixture.doCleanups()


def test_native_wrong_bytes_cannot_replace_retained_history(monkeypatch):
    fixture=fixtures.ProviderFallbackRegressionTests();fixture.setUp()
    install_selected(monkeypatch,lambda fd:json.dumps({"messages":[{"role":"assistant","content":"foreign"}]}).encode())
    try:
        brain=parent(monkeypatch,fixture,lambda path:path.write_text(json.dumps({"messages":[NEW]})))
        brain.reply("fixture",on_phrase=lambda _:None)
        assert brain.messages==[OLD]
    finally:fixture.doCleanups()


def test_substituted_result_symlink_never_imports_foreign_history(monkeypatch):
    fixture=fixtures.ProviderFallbackRegressionTests();fixture.setUp()
    foreign=fixture.root/"foreign.json"
    foreign.write_text(json.dumps({"messages":[NEW]}));foreign.chmod(0o600)
    def substitute(path):path.unlink();path.symlink_to(foreign)
    try:
        brain=parent(monkeypatch,fixture,substitute)
        brain.reply("fixture",on_phrase=lambda _:None)
        assert brain.messages==[OLD] and foreign.exists()
    finally:fixture.doCleanups()
