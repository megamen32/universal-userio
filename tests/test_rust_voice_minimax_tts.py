"""Actual configured MiniMax one-shot TTS, synthetic WAV and injected transport."""
import asyncio
import audioop
from dataclasses import replace
import json
import sys
import urllib.error
import urllib.request
from unittest.mock import patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from test_rust_voice_qwen_warm_http import config,select,fixture_wav,PCM
from test_rust_voice_https_tls import protected_ca


def selected(monkeypatch,transport=None):
    decoded,quality=select(monkeypatch,lambda *_:pytest.fail("wrong warm route"))
    if transport is not None:
        sys.modules["_userio_core"].speech_minimax_tts_http=transport
    return decoded,quality


def settings(config):
    return replace(config,tts_provider="minimax",tts_url="http://fixture.invalid/minimax",
                   tts_api_key="fixture-bearer",tts_model="fixture-model",tts_voice_id="fixture-voice",
                   request_timeout=11.5)


def response(wav):
    return json.dumps({"base_resp":{"status_code":0},"data":{"audio":wav.hex()}}).encode()


def test_actual_minimax_selected_provider_key_model_voice_and_quality(config,monkeypatch):
    bridge=fixtures.bridge
    config=settings(config)
    wav=fixture_wav();raw=response(wav);seen=[]
    decoded,quality=selected(monkeypatch,lambda *args:seen.append(args) or (200,raw))
    pipeline=bridge.LocalSpeechPipeline(config)
    text="Fixture MiniMax"
    cleaned=bridge.text_for_speech(text)
    controller=bridge.CallController.__new__(bridge.CallController)
    controller.config=config
    controller._primary_voice=pipeline.synthesize
    with patch.object(bridge,"_request",return_value=(raw,"application/json")) as legacy, \
         patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        direct=pipeline.synthesize(text)
        result=asyncio.run(controller._synthesize_with_fallback(text))
    assert seen==[(config.tts_url,config.tts_api_key,config.tts_model,config.tts_voice_id,text,11.5),
                  (config.tts_url,config.tts_api_key,config.tts_model,config.tts_voice_id,cleaned,11.5)]
    expected=audioop.ratecv(PCM,2,1,24000,8000,None)[0]
    assert type(direct) is bytes and direct==result==expected
    assert decoded==[wav,wav]
    assert quality==[(len(expected),expected,len(cleaned))]
    legacy.assert_not_called()


@pytest.mark.parametrize("body,error,pattern",[
    ({"base_resp":{"status_code":2056}},RuntimeError,"status 2056"),
    ({"base_resp":{"status_code":0},"data":{"audio":""}},RuntimeError,"empty audio"),
    ({"base_resp":{"status_code":0},"data":{"audio":"not hex"}},ValueError,"non-hexadecimal"),
])
def test_selected_minimax_provider_status_and_hex_refusal_no_retry(config,monkeypatch,body,error,pattern):
    bridge=fixtures.bridge
    config=settings(config)
    seen=[]
    decoded,_=selected(monkeypatch,lambda *args:seen.append(args) or (200,json.dumps(body).encode()))
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        with pytest.raises(error,match=pattern):
            bridge.LocalSpeechPipeline(config).synthesize("fixture")
    assert len(seen)==1 and not decoded


def test_selected_minimax_missing_status_and_unproven_https_refuse(config,monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    bridge=fixtures.bridge
    config=settings(config)
    selected(monkeypatch)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        with pytest.raises(CoreBindingError):
            bridge.LocalSpeechPipeline(config).synthesize("fixture")
    seen=[]
    decoded,_=selected(monkeypatch,lambda *args:seen.append(args) or (429,b""))
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        with pytest.raises(urllib.error.HTTPError) as error:
            bridge.LocalSpeechPipeline(config).synthesize("fixture")
        with pytest.raises(ValueError,match="native TTS"):
            bridge.LocalSpeechPipeline(replace(config,tts_url="https://fixture.invalid/minimax")).synthesize("fixture")
    assert len(seen)==1 and error.value.code==429 and decoded==[]


def test_minimax_proven_https_keeps_same_ca_and_config(config,protected_ca,monkeypatch):
    bridge=fixtures.bridge
    _,ca=protected_ca
    config=replace(settings(config),tts_url="https://fixture.invalid/minimax")
    seen=[]
    selected(monkeypatch,lambda *args:seen.append(args) or (200,response(fixture_wav())))
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        bridge.LocalSpeechPipeline(config).synthesize("fixture")
    assert seen==[(config.tts_url,config.tts_api_key,config.tts_model,config.tts_voice_id,"fixture",11.5,ca)]


def test_explicit_minimax_rollback_keeps_original_json_and_bearer(config,monkeypatch):
    bridge=fixtures.bridge
    config=replace(settings(config),tts_url="https://fixture.invalid/minimax")
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","python")
    text="Fixture Я"
    with patch.object(bridge,"_request",return_value=(response(fixture_wav()),"application/json")) as legacy:
        bridge.LocalSpeechPipeline(config).synthesize(text)
    assert legacy.call_args.args==(config.tts_url,)
    assert legacy.call_args.kwargs["headers"]=={"Content-Type":"application/json","Authorization":"Bearer fixture-bearer"}
    assert legacy.call_args.kwargs["timeout"]==11.5
    assert json.loads(legacy.call_args.kwargs["data"])=={
        "model":"fixture-model","text":text,"stream":False,"language_boost":"Russian","output_format":"hex",
        "voice_setting":{"voice_id":"fixture-voice","speed":1.0,"vol":1.0,"pitch":0},
        "audio_setting":{"sample_rate":8000,"bitrate":128000,"format":"wav","channel":1}}
