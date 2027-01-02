"""Actual speech preparation callbacks using only synthetic technical samples."""
import audioop
import io
import os
import struct
import sys
import types
import wave
from unittest.mock import patch

import pytest
import test_voice_engine_fast_agent as fixtures
from test_voice_engine_fast_agent import isolate_voice_engine


def wav_bytes(pcm, width, channels, rate=12000):
    output = io.BytesIO()
    with wave.open(output, "wb") as stream:
        stream.setparams((channels, width, rate, 0, "NONE", "not compressed"))
        stream.writeframes(pcm)
    return output.getvalue()


def reference_convert(pcm, width, channels):
    if width != 2:
        pcm = audioop.lin2lin(pcm, width, 2)
    if channels == 2:
        pcm = audioop.tomono(pcm, 2, 0.5, 0.5)
    return pcm


def samples():
    yield bytes([128, 255, 0, 127]), 1, 1
    yield struct.pack("<hhhh", -1, 0, 32767, -32768), 2, 2
    yield bytes([0, 0, 128, 255, 255, 255, 0, 1, 0, 255, 255, 127]), 3, 2
    yield bytes([0, 0, 0, 128, 255, 255, 255, 255, 0, 0, 1, 0, 255, 255, 255, 127]), 4, 1


def chunk(tag, payload):
    return tag + len(payload).to_bytes(4, "little") + payload + bytes(len(payload) % 2)


def riff(*chunks):
    payload = b"WAVE" + b"".join(chunks)
    return b"RIFF" + len(payload).to_bytes(4, "little") + payload


def test_actual_selected_wav_decode_uses_original_content_and_keeps_real_rate(monkeypatch):
    bridge = fixtures.bridge
    seen = []
    def decode(content):
        seen.append(content)
        with wave.open(io.BytesIO(content), "rb") as wav:
            pcm = wav.readframes(wav.getnframes())
            return reference_convert(pcm, wav.getsampwidth(), wav.getnchannels()), wav.getframerate()
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setitem(sys.modules, "_userio_core", types.SimpleNamespace(
        evaluate=lambda _: None, speech_wav_decode=decode))
    expected = []
    for pcm, width, channels in samples():
        content = wav_bytes(pcm, width, channels)
        expected.append(content)
        speech = bridge.wav_to_native_pcm(content)
        assert bytes(speech) == reference_convert(pcm, width, channels)
        assert speech.sample_rate == 12000
        assert speech.applied_speed is None
    fmt = struct.pack("<HHIIHH", 1, 1, 8000, 16000, 2, 16)
    content = riff(chunk(b"JUNK", b"x"), chunk(b"fmt ",fmt), chunk(b"data", b"ab"))
    expected.append(content)
    speech = bridge.wav_to_native_pcm(content)
    assert (bytes(speech), speech.sample_rate) == (b"ab",8000)
    assert seen == expected


def test_actual_selected_readiness_uses_existing_validation_copy_and_preserves_original(monkeypatch):
    bridge = fixtures.bridge
    original = bridge.SpeechPCM(b"\x01\x00"*2000, 16000)
    checked = b"\xe8\x03"*2000
    outcomes = [(0, 3200), (1, 3200), (2, 3200), (3, 3200)]
    seen = []
    def quality(native_len, validation_pcm, text_len):
        seen.append((native_len, validation_pcm, text_len))
        return outcomes.pop(0)
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setitem(sys.modules, "_userio_core", types.SimpleNamespace(
        evaluate=lambda _: None, speech_pcm_quality=quality))
    with patch.object(bridge, "resample_pcm16", return_value=(checked, None)) as resample:
        assert bridge.CallController._require_real_pcm(original, "fixture", "short") is original
        with pytest.raises(ValueError, match="stub audio"):
            bridge.CallController._require_real_pcm(original, "fixture", "short")
        with pytest.raises(ValueError, match="silent or invalid"):
            bridge.CallController._require_real_pcm(original, "fixture", "short")
        with pytest.raises(ValueError, match="60-second"):
            bridge.CallController._require_real_pcm(original, "fixture", "short")
    assert seen == [(len(original), checked, 5)] * 4
    assert resample.call_count == 4


def test_missing_selected_pcm_companion_never_uses_audioop_fallback(monkeypatch):
    bridge = fixtures.bridge
    monkeypatch.setenv("USERIO_CORE_READ_VALIDATION", "rust")
    monkeypatch.setitem(sys.modules, "_userio_core", types.SimpleNamespace(evaluate=lambda _: None))
    with pytest.raises(ValueError):
        bridge.wav_to_native_pcm(wav_bytes(b"\x01\x02", 2, 1))
    with pytest.raises(ValueError):
        bridge.CallController._require_real_pcm(b"\xe8\x03"*2000, "fixture", "short")
