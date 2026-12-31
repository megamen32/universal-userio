"""Actual engine prompt-file construction; synthetic runner never calls model."""
import importlib
import json
import subprocess
import sys
import types
from pathlib import Path
from unittest.mock import Mock
import pytest
import test_voice_engine_fast_agent as fixtures

RECEIPT={"role":"user","content":[],"tool_results":{"fixture":{"status":"unknown","numeric":0.12345678901234567}}}


def install_selected(monkeypatch, fn):
    evaluate=lambda _:None
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=evaluate,voice_sdk_prompt=fn))
    try:gate=importlib.import_module("universal_userio.voice.agentcall_sdk_prompt")
    except ModuleNotFoundError:return
    monkeypatch.setattr(gate,"configured_read_evaluator",lambda:evaluate)


def test_native_assembly_is_actual_prompt_preserving_prior_receipt(monkeypatch):
    fixture=fixtures.ProviderFallbackRegressionTests();fixture.setUp()
    seen=[];requests=[]
    def assembly(messages,history,prompt,interrupted):
        assert messages[0] is RECEIPT
        seen.append((history,prompt,interrupted))
        return [*messages,{"role":"user","content":[{"type":"text","text":"native fixture"}]}]
    install_selected(monkeypatch,assembly)
    def runner(command,**kwargs):
        requests.append(json.loads(Path(command[command.index("--prompt-file")+1]).read_text()))
        return subprocess.CompletedProcess(command,0,stdout="fixture answer",stderr="")
    try:
        brain=fixture.brain(runner);brain.messages=[RECEIPT];brain.turn_interrupted=True
        monkeypatch.setattr(brain,"_provider_route",lambda:("fixture","http://fixture.invalid","fixture"))
        brain.reply("fixture")
        assert len(seen)==1 and seen[0][2] is True
        assert requests==[{"messages":[RECEIPT,{"role":"user","content":[{"type":"text","text":"native fixture"}]}]}]
        assert brain.messages[0] is RECEIPT
    finally:fixture.doCleanups()


def test_native_prompt_refusal_precedes_runner_and_cleans_context(monkeypatch):
    fixture=fixtures.ProviderFallbackRegressionTests();fixture.setUp()
    def refuse(*args):raise ValueError("fixture prompt refused")
    install_selected(monkeypatch,refuse)
    runner=Mock(return_value=subprocess.CompletedProcess([],0,stdout="fixture answer",stderr=""))
    try:
        brain=fixture.brain(runner)
        monkeypatch.setattr(brain,"_provider_route",lambda:("fixture","http://fixture.invalid","fixture"))
        with pytest.raises(ValueError,match="fixture prompt refused"):brain.reply("fixture")
        runner.assert_not_called();assert not list(fixture.root.glob("turn-*"))
    finally:fixture.doCleanups()


def test_native_exact_prompt_object_identity_and_fallback_if_built():
    from universal_userio.voice.agentcall_sdk_prompt import _legacy_prompt
    native=pytest.importorskip("_userio_core")
    if not hasattr(native,"voice_sdk_prompt"):pytest.skip("native prompt not built")
    history=[("ассистент","fixture opening"),("пользователь","fixture previous")]
    for messages in ([RECEIPT],[]):
        for interrupted in (False,True):
            result=native.voice_sdk_prompt(messages,history,"fixture current",interrupted)
            assert result==_legacy_prompt(messages,history,"fixture current",interrupted)
            if messages:assert result[0] is RECEIPT
