"""Selected existing PCM callers use synthetic technical samples only."""
import audioop
import struct
import sys
import types
from unittest.mock import patch
import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine
from universal_userio.voice import agentcall_dot as dot


def pcm(*samples):
    return struct.pack("<" + "h"*len(samples), *samples)


@pytest.fixture
def selected(monkeypatch):
    seen = []
    def resample(data, source, target, state):
        seen.append((data, source, target, state))
        return audioop.ratecv(data, 2, 1, source, target, state)
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setitem(sys.modules, "_userio_core", types.SimpleNamespace(
        evaluate=lambda _: None, speech_pcm_resample=resample))
    return seen


def test_bridge_preserves_chunk_and_rate_change_state(selected):
    state = None
    expected = []
    for data, source, target in [(pcm(-32768,-1,0,1,32767),2,3),
                                  (b"",2,3), (pcm(12,-12),2,3), (pcm(7,-7,4),7,3)]:
        expected.append((data,source,target,state))
        reference = audioop.ratecv(data,2,1,source,target,state)
        result = fixtures.bridge.resample_pcm16(data,source,target,state)
        assert result == reference
        state = result[1]
    assert selected == expected


def test_dot_preserves_two_packet_down_and_first_packet_seed(selected):
    caller = dot._CallerPCM(48000)
    state = None
    expected = []
    for body in [pcm(*range(960)), pcm(*range(-480,480))]:
        expected.append((body,48000,8000,state))
        data,state = audioop.ratecv(body,2,1,48000,8000,state)
        assert caller.to_dot(dot.MATRIX_AUDIO,body) == data
    body = pcm(*range(160))
    expected.append((body[:2],8000,48000,None))
    _,state = audioop.ratecv(body[:2],2,1,8000,48000,None)
    expected.append((body,8000,48000,state))
    data,state = audioop.ratecv(body,2,1,8000,48000,state)
    assert len(data) == 1920
    assert caller.to_caller(body) == dot.frame(dot.MATRIX_AUDIO,data)
    expected.append((body,8000,48000,state))
    data,state = audioop.ratecv(body,2,1,8000,48000,state)
    assert caller.to_caller(body) == dot.frame(dot.MATRIX_AUDIO,data)
    assert selected == expected


def test_actual_tempo_error_preserves_natural_rate_and_metadata(selected):
    bridge = fixtures.bridge
    original = bridge.SpeechPCM(pcm(120,-100,255,-50),12000,applied_speed=1.1)
    with patch.object(bridge,"tempo_pcm",side_effect=RuntimeError("fixture")):
        result = bridge.live_tempo(original,1.3,8000)
    expected,_ = audioop.ratecv(original,2,1,12000,8000,None)
    assert (bytes(result),result.sample_rate,result.applied_speed) == (expected,8000,1.1)
    assert selected == [(original,12000,8000,None)]


def test_missing_selected_companion_fails_closed(monkeypatch):
    from universal_userio.rust_core_binding import CoreBindingError
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setitem(sys.modules,"_userio_core",types.SimpleNamespace(evaluate=lambda _: None))
    with pytest.raises(CoreBindingError):
        fixtures.bridge.resample_pcm16(pcm(1,2),8000,48000,None)
