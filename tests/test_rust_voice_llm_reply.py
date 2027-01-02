"""Actual raw voice opening/reply/warm, injected provider only and no tool effects."""
from dataclasses import replace
import json
import sys
import types
import urllib.error
import urllib.request
from unittest.mock import patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from test_rust_voice_https_tls import protected_ca


@pytest.fixture
def config(monkeypatch):
    bridge=fixtures.bridge
    monkeypatch.delenv("SSL_CERT_FILE",raising=False)
    monkeypatch.setattr(urllib.request,"getproxies",lambda:{})
    return replace(bridge.BackendConfig.from_environment(),llm_provider="ollama",
        llm_url="http://fixture.invalid/api/chat",llm_model="fixture-model",llm_api_key="fixture-key",
        llm_max_completion_tokens=321,llm_reasoning_effort="high",request_timeout=7.25,
        system_prompt="fixture system",fast_agent_fallback_enabled=False)


def install(monkeypatch,reply=None,warm=None):
    module=types.SimpleNamespace(evaluate=lambda _:None)
    if reply is not None:module.voice_llm_reply_http=reply
    if warm is not None:module.voice_llm_warm_http=warm
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",module)


def test_actual_ollama_reply_and_startup_warm_use_retained_config(config,monkeypatch):
    bridge=fixtures.bridge
    seen=[]
    install(monkeypatch,lambda *args:seen.append(("reply",args)) or (200,b'{"message":{"content":" fixture answer "}}'),
            lambda *args:seen.append(("warm",args)) or (200,b"{}"))
    pipeline=bridge.LocalSpeechPipeline(config)
    with patch.object(bridge,"_request",side_effect=[(b'{"message":{"content":" fixture answer "}}',"application/json"),(b"{}","application/json")]) as legacy:
        assert pipeline.reply(bridge.RecognizedSpeech("fixture user",1.0,0.2))=="fixture answer"
        assert pipeline.warm() is None
        assert bridge.LocalSpeechPipeline(replace(config,llm_provider="openai-compatible")).warm() is None
    assert seen==[("reply",(config.llm_url,config.llm_api_key,"ollama",config.llm_model,
                            [("system","fixture system"),("user","fixture user")],321,"high",7.25)),
                  ("warm",("http://fixture.invalid/api/generate",config.llm_model,7.25))]
    assert pipeline.history==[{"role":"system","content":"fixture system"},{"role":"user","content":"fixture user"},
                              {"role":"assistant","content":"fixture answer"}]
    legacy.assert_not_called()


def test_actual_openai_definite_refusal_selects_existing_glm_once(config,monkeypatch):
    bridge=fixtures.bridge
    config=replace(config,llm_provider="openai-compatible",llm_url="http://fixture.invalid/chat/completions",
        fast_agent_fallback_enabled=True,fast_agent_model="fixture-sdk-primary",
        fast_agent_base_url="http://fixture.invalid/v1",llm_fallback_model="fixture-real-glm")
    primary=(config.fast_agent_model,config.fast_agent_base_url,config.llm_api_key)
    fallback=("fixture-sdk-alias","http://fixture-fallback.invalid/v4/","fixture-fallback-key")
    seen=[]
    def reply(*args):
        seen.append(args)
        return (429,b"") if len(seen)==1 else (200,b'{"choices":[{"message":{"content":"<think>private</think> final answer"}}]}')
    install(monkeypatch,reply=reply)
    pipeline=bridge.LocalSpeechPipeline(config)
    with patch.object(bridge.VoiceProviderRouter,"_provider_route",return_value=primary), \
         patch.object(bridge.VoiceProviderRouter,"_fallback_route",return_value=fallback), \
         patch.object(bridge.VoiceProviderRouter,"_mark_primary_unavailable") as marked, \
         patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")), \
         patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        assert pipeline.reply("fixture user")=="final answer"
    history=[("system","fixture system"),("user","fixture user")]
    assert seen==[(config.llm_url,config.llm_api_key,"openai-compatible",config.llm_model,history,321,"high",7.25),
                  ("http://fixture-fallback.invalid/v4/chat/completions","fixture-fallback-key","glm-fallback",
                   config.llm_fallback_model,history,321,"high",7.25)]
    marked.assert_called_once()
    assert pipeline.history[-1]=={"role":"assistant","content":"final answer"}


def test_selected_only_proven_connection_reset_retries_once(config,monkeypatch):
    bridge=fixtures.bridge
    seen=[]
    def reset_once(*args):
        seen.append(args)
        if len(seen)==1:raise ConnectionResetError("fixture reset")
        return 200,b'{"message":{"content":"answer"}}'
    install(monkeypatch,reply=reset_once)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")), \
         patch.object(bridge.time,"sleep") as pause:
        assert bridge.LocalSpeechPipeline(config).reply("fixture")=="answer"
    assert len(seen)==2 and seen[0]==seen[1]
    pause.assert_called_once_with(2)
    seen.clear()
    def unknown(*args):
        seen.append(args)
        raise OSError("fixture ambiguous transport")
    install(monkeypatch,reply=unknown)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")), \
         patch.object(bridge.time,"sleep") as pause:
        with pytest.raises(urllib.error.URLError):
            bridge.LocalSpeechPipeline(config).reply("fixture")
    assert len(seen)==1
    pause.assert_not_called()


def test_missing_selected_provider_and_status_refusal_do_not_call_legacy(config,monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    bridge=fixtures.bridge
    install(monkeypatch)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        with pytest.raises(CoreBindingError):
            bridge.LocalSpeechPipeline(config).reply("fixture")
        with pytest.raises(CoreBindingError):
            bridge.LocalSpeechPipeline(config).warm()
    seen=[]
    install(monkeypatch,reply=lambda *args:seen.append(args) or (503,b""))
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        with pytest.raises(bridge.VoiceModelRefused) as refused:
            bridge.LocalSpeechPipeline(config).reply("fixture")
    assert refused.value.status==503 and len(seen)==1


def test_actual_proven_https_reply_and_warm_keep_same_ca(config,protected_ca,monkeypatch):
    bridge=fixtures.bridge
    _,ca=protected_ca
    config=replace(config,llm_url="https://fixture.invalid/api/chat")
    seen=[]
    install(monkeypatch,reply=lambda *args:seen.append(args) or (200,b'{"message":{"content":"fixture"}}'),
            warm=lambda *args:seen.append(args) or (200,b"{}"))
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        pipeline=bridge.LocalSpeechPipeline(config)
        assert pipeline.reply("fixture")=="fixture"
        pipeline.warm()
    assert seen[0][-2:]==(7.25,ca)
    assert seen[1]==("https://fixture.invalid/api/generate",config.llm_model,7.25,ca)


def test_explicit_rollback_preserves_ollama_json_and_warm(config,monkeypatch):
    bridge=fixtures.bridge
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","python")
    pipeline=bridge.LocalSpeechPipeline(config)
    with patch.object(bridge,"_request",side_effect=[(b'{"message":{"content":"answer"}}',"application/json"),(b"{}","application/json")]) as legacy:
        assert pipeline.reply("fixture")=="answer"
        pipeline.warm()
    reply,warm=legacy.call_args_list
    assert reply.args==(config.llm_url,) and reply.kwargs["headers"]["Authorization"]=="Bearer fixture-key"
    assert json.loads(reply.kwargs["data"])=={"model":config.llm_model,"messages":[{"role":"system","content":"fixture system"},{"role":"user","content":"fixture"}],
        "stream":False,"think":False,"keep_alive":"30m","options":{"temperature":0.2,"num_predict":100}}
    assert warm.args==("http://fixture.invalid/api/generate",)
    assert warm.kwargs["headers"]=={"Content-Type":"application/json"}
    assert json.loads(warm.kwargs["data"])=={"model":config.llm_model,"prompt":"","stream":False,"keep_alive":"30m"}
