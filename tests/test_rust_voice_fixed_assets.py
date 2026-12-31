"""Existing host fixed-speech producer and consumer, synthetic PCM only."""
import asyncio
import sys
import types
from unittest.mock import patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


class Cache:
    def __init__(self):
        self.rows = {}
        self.events = []
    def put(self, text, pcm, rate, speed):
        self.events.append(("put",text,pcm,rate,speed))
        self.rows[text] = pcm,rate,speed
    def get(self,text):
        self.events.append(("get",text))
        return self.rows.get(text)
    def contains(self,text):
        return text in self.rows
    def length(self):
        return len(self.rows)
    def remove(self,text):
        return self.rows.pop(text,None) is not None


@pytest.fixture
def isolated_cache(monkeypatch):
    bridge = fixtures.bridge
    monkeypatch.setattr(bridge,"READY_SPEECH",type(bridge.READY_SPEECH)())
    monkeypatch.setattr(bridge,"OWNER_GREETING","Greeting")
    monkeypatch.setattr(bridge,"LOADING_WORDS",("Loading",))
    monkeypatch.setattr(bridge,"WAITING_WORDS",())
    monkeypatch.setattr(bridge,"CODE_WORDS",())
    monkeypatch.setitem(sys.modules,"agentcall_dot",types.SimpleNamespace(dots=lambda: []))
    return bridge


def test_actual_fixed_producer_retries_and_publishes_only_completed_asset(isolated_cache,monkeypatch,tmp_path):
    bridge = isolated_cache
    cache = Cache()
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(
        evaluate=lambda _: None, voice_fixed_speech_cache=lambda: cache))
    source = tmp_path/"fixture.wav"
    source.write_bytes(b"synthetic fixture")
    config = types.SimpleNamespace(incoming_greeting_wav=source,speech_speed=1.2)
    greeting = bridge.SpeechPCM(b"\x10\x00"*1600,12000)
    speech = bridge.SpeechPCM(b"\x20\x00"*1600,16000)
    rendered = bridge.SpeechPCM(b"\x30\x00"*1600,8000,1.2)
    order = []
    class FakeController:
        def _primary_voice(self,text):
            order.append(("provider",text))
            return speech
        def _require_real_pcm(self,pcm,tag,text):
            order.append(("quality",pcm,tag,text))
            return pcm
    loading = bridge.text_for_speech("Loading")
    greeting_text = bridge.text_for_speech("Greeting")
    def tempo(pcm,speed):
        order.append(("tempo",pcm,speed))
        if pcm is speech and sum(row[0]=="tempo" and row[1] is speech for row in order)==1:
            raise RuntimeError("fixture not ready")
        return rendered
    async def no_wait(seconds):
        assert seconds == 10
        assert loading not in bridge.READY_SPEECH
        order.append(("retry",))
    original = bridge.CallController
    with patch.object(bridge,"CallController",return_value=FakeController()), \
         patch.object(bridge,"wav_to_native_pcm",return_value=greeting) as wav, \
         patch.object(bridge,"tempo_pcm",side_effect=tempo), \
         patch.object(bridge.asyncio,"sleep",side_effect=no_wait):
        asyncio.run(bridge.prepare_fixed_speech(config))
        asyncio.run(bridge.prepare_fixed_speech(config))
    wav.assert_called_once_with(b"synthetic fixture")
    assert order == [
        ("quality",greeting,"fixed-speech",greeting_text),("tempo",greeting,1.2),
        ("provider",loading),("quality",speech,"fixed-speech",loading),("tempo",speech,1.2),
        ("retry",),("provider",loading),("quality",speech,"fixed-speech",loading),("tempo",speech,1.2)]
    consumer = original.__new__(original)
    consumer.config = config
    consumer._primary_voice = lambda _: pytest.fail("ready cache must not synthesize")
    actual = asyncio.run(consumer._synthesize_with_fallback("Loading"))
    assert (bytes(actual),actual.sample_rate,actual.applied_speed)==(bytes(rendered),8000,1.2)
    assert len(bridge.READY_SPEECH)==2
    assert cache.events == [("put",greeting_text,bytes(rendered),8000,1.2),
                            ("put",loading,bytes(rendered),8000,1.2),("get",loading)]


def test_missing_selected_cache_refuses_before_asset_or_provider(isolated_cache,monkeypatch,tmp_path):
    bridge = isolated_cache
    from universal_userio.rust_core_binding import CoreBindingError
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION","rust")
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=lambda _: None))
    config = types.SimpleNamespace(incoming_greeting_wav=tmp_path/"absent.wav",speech_speed=1.0)
    with patch.object(bridge,"CallController",side_effect=AssertionError("provider constructed")):
        with pytest.raises(CoreBindingError):
            asyncio.run(bridge.prepare_fixed_speech(config))
