"""Actual selected qwen-site TTS path, synthetic WAV and injected transport."""
from dataclasses import replace
import sys
import urllib.error
import urllib.request
from unittest.mock import patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from test_rust_voice_qwen_warm_http import config,select,fixture_wav,PCM


def selected(monkeypatch,transport=None):
    decoded,quality=select(monkeypatch,lambda *_:pytest.fail("wrong warm route"))
    if transport is not None:
        sys.modules["_userio_core"].speech_qwen_site_http=transport
    return decoded,quality


def test_actual_qwen_site_selected_same_config_uid_and_wav(config,monkeypatch):
    bridge=fixtures.bridge
    config=replace(config,tts_provider="qwen-site",tts_url="http://fixture.invalid:30802/site/",
                   tts_uid="fixture-uid",tts_api_key="not-used-fixture")
    seen=[];wav=fixture_wav()
    decoded,_=selected(monkeypatch,lambda *args:seen.append(args) or (200,wav))
    text="Fixture ~ * + & Я"
    with patch.object(bridge,"_request",side_effect=[(b'{"audio_url":"/asset.wav"}',"application/json"),(wav,"audio/wav")]) as legacy, \
         patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        result=bridge.LocalSpeechPipeline(config).synthesize(text)
    assert seen==[(config.tts_url,text,config.tts_engine,config.tts_uid,config.request_timeout)]
    assert decoded==[wav] and (bytes(result),result.sample_rate)==(PCM,24000)
    legacy.assert_not_called()


@pytest.mark.parametrize("route",["https","proxy"])
def test_selected_qwen_site_unproven_route_fails_closed(config,monkeypatch,route):
    bridge=fixtures.bridge
    config=replace(config,tts_provider="qwen-site",tts_url="http://fixture.invalid/site/")
    selected(monkeypatch,lambda *_:pytest.fail("unproven route cannot dispatch"))
    if route=="https":
        config=replace(config,tts_url=config.tts_url.replace("http:","https:"))
    else:
        monkeypatch.setattr(urllib.request,"getproxies",lambda:{"http":"http://fixture-proxy.invalid:80"})
        monkeypatch.setattr(urllib.request,"proxy_bypass",lambda _:False)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")), \
         patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        with pytest.raises(ValueError,match="native TTS"):
            bridge.LocalSpeechPipeline(config).synthesize("fixture")


def test_selected_qwen_site_missing_and_refused_or_invalid_asset_no_retry(config,monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    bridge=fixtures.bridge
    config=replace(config,tts_provider="qwen-site",tts_url="http://fixture.invalid/site/")
    selected(monkeypatch)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        with pytest.raises(CoreBindingError):
            bridge.LocalSpeechPipeline(config).synthesize("fixture")
    seen=[]
    decoded,_=selected(monkeypatch,lambda *args:seen.append(args) or (503,b""))
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        with pytest.raises(urllib.error.HTTPError) as error:
            bridge.LocalSpeechPipeline(config).synthesize("fixture")
    assert error.value.code==503 and len(seen)==1 and decoded==[]
    def invalid(*args):
        seen.append(args)
        raise ValueError("invalid native TTS asset response")
    decoded,_=selected(monkeypatch,invalid)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        with pytest.raises(ValueError,match="invalid native TTS asset"):
            bridge.LocalSpeechPipeline(config).synthesize("fixture")
    assert len(seen)==2 and decoded==[]
