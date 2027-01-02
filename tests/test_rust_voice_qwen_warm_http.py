"""Actual qwen-warm TTS callbacks using synthetic technical WAV only."""
import asyncio
import audioop
from dataclasses import replace
import io
import struct
import sys
import types
import urllib.error
import urllib.parse
import urllib.request
from unittest.mock import patch
import wave
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


PCM=struct.pack("<4800h",*([100,-100]*2400))
def fixture_wav():
    stream=io.BytesIO()
    with wave.open(stream,"wb") as writer:
        writer.setparams((1,2,24000,0,"NONE","not compressed"))
        writer.writeframes(PCM)
    return stream.getvalue()


@pytest.fixture
def config(monkeypatch):
    monkeypatch.delenv("SSL_CERT_FILE",raising=False)
    monkeypatch.setattr(urllib.request,"getproxies",lambda:{})
    bridge=fixtures.bridge
    return replace(bridge.BackendConfig.from_environment(),tts_provider="qwen-warm",
                   tts_url="http://fixture.invalid:30802/synthesize?fixture=1",
                   tts_engine="qwen ~ * +",tts_api_key="not-used-fixture",tts_uid="not-used-uid",
                   request_timeout=9.25,tts_primary_timeout=5.0)


def select(monkeypatch,transport=None):
    decoded=[];quality=[]
    def decode(wav):
        decoded.append(wav)
        with wave.open(io.BytesIO(wav),"rb") as reader:
            return reader.readframes(reader.getnframes()),reader.getframerate()
    def check(native_len,validation,text_len):
        quality.append((native_len,validation,text_len))
        return 0,3200
    module=types.SimpleNamespace(evaluate=lambda _:None,speech_wav_decode=decode,speech_pcm_quality=check,
        speech_pcm_resample=lambda data,source,target,state:audioop.ratecv(data,2,1,source,target,state))
    if transport is not None:module.speech_warm_tts_http=transport
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",module)
    return decoded,quality


def test_actual_selected_qwen_warm_route_and_wav_quality(config,monkeypatch):
    bridge=fixtures.bridge
    wav=fixture_wav();seen=[]
    def native(*args):
        seen.append(args)
        return 200,wav
    decoded,quality=select(monkeypatch,native)
    pipeline=bridge.LocalSpeechPipeline(config)
    text="Fixture + ~ * & Я"
    controller=bridge.CallController.__new__(bridge.CallController)
    controller.config=config
    controller._primary_voice=pipeline.synthesize
    cleaned=bridge.text_for_speech(text)
    with patch.object(bridge,"_request",return_value=(wav,"audio/wav")) as legacy, \
         patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        direct=pipeline.synthesize(text)
        result=asyncio.run(controller._synthesize_with_fallback(text))
    assert seen==[(config.tts_url,text,config.tts_engine,9.25),
                  (config.tts_url,cleaned,config.tts_engine,9.25)]
    assert decoded==[wav,wav]
    assert (bytes(direct),direct.sample_rate)==(PCM,24000)
    assert (bytes(result),result.sample_rate)==(PCM,24000)
    assert quality==[(len(PCM),audioop.ratecv(PCM,2,1,24000,8000,None)[0],len(cleaned))]
    legacy.assert_not_called()


@pytest.mark.parametrize("route",["https","proxy"])
def test_selected_qwen_warm_unported_route_fails_closed(config,monkeypatch,route):
    bridge=fixtures.bridge
    select(monkeypatch,lambda *_:pytest.fail("unproven route cannot dispatch"))
    if route=="https":
        config=replace(config,tts_url=config.tts_url.replace("http:","https:"))
    else:
        monkeypatch.setattr(urllib.request,"getproxies",lambda:{"http":"http://fixture-proxy.invalid:80"})
        monkeypatch.setattr(urllib.request,"proxy_bypass",lambda _:False)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")), \
         patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        with pytest.raises(ValueError,match="native TTS"):
            bridge.LocalSpeechPipeline(config).synthesize("fixture")


def test_missing_selected_qwen_warm_and_status_refusal_never_retry(config,monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    bridge=fixtures.bridge
    select(monkeypatch)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        with pytest.raises(CoreBindingError):
            bridge.LocalSpeechPipeline(config).synthesize("fixture")
    seen=[]
    decoded,_=select(monkeypatch,lambda *args:seen.append(args) or (503,b""))
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        with pytest.raises(urllib.error.HTTPError) as error:
            bridge.LocalSpeechPipeline(config).synthesize("fixture")
    assert error.value.code==503 and len(seen)==1 and decoded==[]


def test_explicit_qwen_warm_python_rollback_keeps_exact_original_form(config,monkeypatch):
    bridge=fixtures.bridge
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","python")
    config=replace(config,tts_url=config.tts_url.replace("http:","https:"))
    text="Fixture + ~ * & Я"
    with patch.object(bridge,"_request",return_value=(fixture_wav(),"audio/wav")) as legacy:
        result=bridge.LocalSpeechPipeline(config).synthesize(text)
    assert (bytes(result),result.sample_rate)==(PCM,24000)
    assert legacy.call_args.args==(config.tts_url,)
    assert legacy.call_args.kwargs=={"data":urllib.parse.urlencode({"text":text,"language":"Russian","engine":config.tts_engine}).encode(),
                                    "headers":{"Content-Type":"application/x-www-form-urlencoded"},"timeout":9.25}


def test_qwen_site_uses_original_two_steps_not_warm_transport(config,monkeypatch):
    bridge=fixtures.bridge
    config=replace(config,tts_provider="qwen-site",tts_url="https://fixture.invalid")
    select(monkeypatch,lambda *_:pytest.fail("not the qwen-warm route"))
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","python")
    with patch.object(bridge,"_request",side_effect=[(b'{"audio_url":"/asset.wav"}',"application/json"),(fixture_wav(),"audio/wav")]) as legacy:
        result=bridge.LocalSpeechPipeline(config).synthesize("fixture")
    assert (bytes(result),result.sample_rate)==(PCM,24000)
    assert [call.args[0] for call in legacy.call_args_list]==["https://fixture.invalid/api/speak","https://fixture.invalid/asset.wav"]
    assert legacy.call_args_list[0].kwargs["headers"]["x-tts-uid"]==config.tts_uid
