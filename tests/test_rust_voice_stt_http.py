"""Actual live-speech STT callback with synthetic PCM and injected transport only."""
import audioop
from dataclasses import replace
import io
import json
import struct
import sys
import types
import urllib.error
import urllib.request
from unittest.mock import patch
import wave
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


PCM=struct.pack("<160h",*range(160))


def fixture_digital_silence(pcm):
    # Transport tests simulate the selected native module. Preserve the independently
    # tested legacy audioop oracle for this required pure companion.
    return not pcm or audioop.max(audioop.bias(pcm,2,-audioop.avg(pcm,2)),2)<=1


@pytest.fixture
def config(monkeypatch):
    monkeypatch.delenv("SSL_CERT_FILE",raising=False)
    monkeypatch.setattr(urllib.request,"getproxies",lambda:{})
    bridge=fixtures.bridge
    return replace(bridge.BackendConfig.from_environment(),stt_url="http://fixture.invalid:7653/v1/audio/transcriptions?fixture=1",
                   stt_api_key="fixture-key",stt_model="fixture-model",language="ru",request_timeout=12.5,stt_stream=False)


def select(monkeypatch,transport=None):
    module=types.SimpleNamespace(evaluate=lambda _:None,
        voice_digital_silence=fixture_digital_silence,
        speech_pcm_resample=lambda data,source,target,state:audioop.ratecv(data,2,1,source,target,state))
    if transport is not None:module.speech_stt_http=transport
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",module)


def test_actual_selected_stt_preserves_exact_route_audio_model_and_response(config,monkeypatch):
    bridge=fixtures.bridge
    seen=[]
    def native(*args):
        seen.append(args)
        return 200,json.dumps({"text":"  fixture recognized  ","served_model":"small-fixture"}).encode()
    select(monkeypatch,native)
    with patch.object(bridge,"_request",return_value=(b'{"text":"fixture recognized","served_model":"small-fixture"}',"application/json")) as legacy, \
         patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        result=bridge.LocalSpeechPipeline(config).transcribe(PCM)
    assert result=="fixture recognized" and result.rough
    assert len(seen)==1
    url,key,model,language,boundary,wav,timeout=seen[0]
    assert (url,key,model,language,timeout)==(config.stt_url,config.stt_api_key,config.stt_model,"ru",12.5)
    assert boundary.startswith("agentcall-") and len(boundary)==42
    with wave.open(io.BytesIO(wav),"rb") as reader:
        assert (reader.getframerate(),reader.getnchannels(),reader.getsampwidth())==(48000,1,2)
        assert reader.readframes(reader.getnframes())==audioop.ratecv(PCM,2,1,8000,48000,None)[0]
    legacy.assert_not_called()


@pytest.mark.parametrize("route",["https","proxy"])
def test_unported_selected_routes_fail_closed_before_provider(config,monkeypatch,route):
    bridge=fixtures.bridge
    select(monkeypatch,lambda *_:pytest.fail("unproven native route"))
    if route=="https":
        config=replace(config,stt_url=config.stt_url.replace("http:","https:"))
    else:
        monkeypatch.setattr(urllib.request,"getproxies",lambda:{"http":"http://fixture-proxy.invalid:80"})
        monkeypatch.setattr(urllib.request,"proxy_bypass",lambda _:False)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport must not run")), \
         patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        with pytest.raises(ValueError,match="native STT"):
            bridge.LocalSpeechPipeline(config).transcribe(PCM)


def test_missing_selected_transport_and_http_status_refuse_without_retry(config,monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    bridge=fixtures.bridge
    select(monkeypatch)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport must not run")):
        with pytest.raises(CoreBindingError):
            bridge.LocalSpeechPipeline(config).transcribe(PCM)
    seen=[]
    select(monkeypatch,lambda *args:seen.append(args) or (429,b""))
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport must not run")):
        with pytest.raises(urllib.error.HTTPError) as error:
            bridge.LocalSpeechPipeline(config).transcribe(PCM)
    assert error.value.code==429 and len(seen)==1


def test_explicit_rollback_https_still_uses_original_transport(config,monkeypatch):
    bridge=fixtures.bridge
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","python")
    config=replace(config,stt_url=config.stt_url.replace("http:","https:"))
    with patch.object(bridge,"_request",return_value=(b'{"text":"fixture","served_model":"large-fixture"}',"application/json")) as legacy:
        result=bridge.LocalSpeechPipeline(config).transcribe(PCM)
    assert result=="fixture" and not result.rough
    assert legacy.call_args.args==(config.stt_url,)
    assert legacy.call_args.kwargs["headers"]["Authorization"]=="Bearer fixture-key"
