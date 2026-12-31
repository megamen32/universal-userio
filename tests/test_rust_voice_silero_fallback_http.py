"""Actual CPU Silero fallback uses retained route, synthetic WAV only."""
import asyncio
import audioop
from dataclasses import replace
import urllib.parse
import urllib.request
from unittest.mock import patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from test_rust_voice_qwen_warm_http import config,select,fixture_wav,PCM


@pytest.fixture
def controller(config,monkeypatch):
    bridge=fixtures.bridge
    monkeypatch.setenv("AGENTCALL_TTS_PHONE_FALLBACK","0")
    monkeypatch.setenv("AGENTCALL_TTS_SILERO_URL","http://fixture.invalid:30802/synthesize?silero=1")
    controller=bridge.CallController.__new__(bridge.CallController)
    controller.config=replace(config,tts_engine="not-silero",request_timeout=99.)
    def primary(_):
        raise RuntimeError("fixture primary unavailable")
    controller._primary_voice=primary
    return controller


def test_actual_primary_failure_selects_native_silero_and_same_quality(controller,monkeypatch):
    bridge=fixtures.bridge
    seen=[];wav=fixture_wav()
    decoded,quality=select(monkeypatch,lambda *args:seen.append(args) or (200,wav))
    text="Fixture Silero"
    cleaned=bridge.text_for_speech(text)
    controller._synthesize_shim=lambda _:pytest.fail("valid Silero must not use shim")
    with patch.object(bridge,"_request",return_value=(wav,"audio/wav")) as legacy, \
         patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        result=asyncio.run(controller._synthesize_with_fallback(text))
    assert seen==[("http://fixture.invalid:30802/synthesize?silero=1",cleaned,"silero",10)]
    assert decoded==[wav]
    assert (bytes(result),result.sample_rate)==(PCM,24000)
    assert quality==[(len(PCM),audioop.ratecv(PCM,2,1,24000,8000,None)[0],len(cleaned))]
    legacy.assert_not_called()


@pytest.mark.parametrize("route",["https","proxy"])
def test_selected_silero_unported_route_refuses_then_existing_shim(controller,monkeypatch,route):
    bridge=fixtures.bridge
    select(monkeypatch,lambda *_:pytest.fail("unproven route cannot dispatch"))
    if route=="https":
        monkeypatch.setenv("AGENTCALL_TTS_SILERO_URL","https://fixture.invalid/synthesize")
    else:
        monkeypatch.setattr(urllib.request,"getproxies",lambda:{"http":"http://fixture-proxy.invalid:80"})
        monkeypatch.setattr(urllib.request,"proxy_bypass",lambda _:False)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")), \
         patch.object(urllib.request,"urlopen",side_effect=AssertionError("network forbidden")):
        with pytest.raises(ValueError,match="native TTS"):
            controller._synthesize_silero("fixture")
        shim=[]
        controller._synthesize_shim=lambda text:shim.append(text) or bridge.SpeechPCM(PCM,24000)
        result=asyncio.run(controller._synthesize_with_fallback("fixture"))
    assert shim==[bridge.text_for_speech("fixture")]
    assert (bytes(result),result.sample_rate)==(PCM,24000)


def test_missing_selected_silero_transport_does_not_call_python_http(controller,monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    bridge=fixtures.bridge
    select(monkeypatch)
    with patch.object(bridge,"_request",side_effect=AssertionError("legacy transport forbidden")):
        with pytest.raises(CoreBindingError):
            controller._synthesize_silero("fixture")


def test_explicit_silero_rollback_uses_existing_form_engine_and_timeout(controller,monkeypatch):
    bridge=fixtures.bridge
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","python")
    monkeypatch.setenv("AGENTCALL_TTS_SILERO_URL","https://fixture.invalid/synthesize")
    text="Fixture + ~ * & Я"
    with patch.object(bridge,"_request",return_value=(fixture_wav(),"audio/wav")) as legacy:
        result=controller._synthesize_silero(text)
    assert (bytes(result),result.sample_rate)==(PCM,24000)
    assert legacy.call_args.args==("https://fixture.invalid/synthesize",)
    assert legacy.call_args.kwargs=={"data":urllib.parse.urlencode({"text":text,"language":"Russian","engine":"silero"}).encode(),
                                    "headers":{"Content-Type":"application/x-www-form-urlencoded"},"timeout":10}
