"""Common PCM format, WAV adaptation and validation."""

from __future__ import annotations

from typing import Any
import audioop
import io
import wave



AUDIO_RATES = {0x10:8000, 0x11:12000, 0x12:16000, 0x13:24000,
               0x14:32000, 0x15:44100, 0x16:48000}

def resample_pcm16(
    pcm: bytes, source_rate: int, target_rate: int, state: Any
) -> tuple[bytes, Any]:
    from _userio_core import voice_resample_pcm16

    return voice_resample_pcm16(pcm, source_rate, target_rate, state)


def pcm_to_wav(pcm: bytes, sample_rate: int = 8_000) -> bytes:
    output = io.BytesIO()
    with wave.open(output, "wb") as wav:
        wav.setnchannels(1)
        wav.setsampwidth(2)
        wav.setframerate(sample_rate)
        wav.writeframes(pcm)
    return output.getvalue()


class SpeechPCM(bytes):
    """Mono PCM16 with its real rate; final transport renders are tempo-marked."""
    def __new__(cls, content, sample_rate=8000, applied_speed=None):
        if not 1 <= sample_rate <= 192000 or (applied_speed is not None and sample_rate not in AUDIO_RATES.values()):
            raise ValueError('invalid speech PCM rate/processing metadata')
        value=super().__new__(cls,content)
        value.sample_rate=sample_rate;value.applied_speed=applied_speed
        return value


def wav_to_native_pcm(content: bytes) -> SpeechPCM:
    with wave.open(io.BytesIO(content), "rb") as wav:
        channels, width, rate = wav.getnchannels(), wav.getsampwidth(), wav.getframerate()
        pcm = wav.readframes(wav.getnframes())
    if width != 2:
        pcm = audioop.lin2lin(pcm, width, 2)
    if channels == 2:
        pcm = audioop.tomono(pcm, 2, 0.5, 0.5)
    elif channels != 1:
        raise ValueError(f"unsupported WAV channel count: {channels}")
    return SpeechPCM(pcm,rate)


def wav_to_pcm8k(content: bytes) -> bytes:
    pcm=wav_to_native_pcm(content)
    if pcm.sample_rate != 8000:
        pcm, _ = resample_pcm16(pcm, pcm.sample_rate, 8000, None)
    return bytes(pcm)


def pcm_playback_seconds(pcm: bytes, speed: float) -> float:
    factor=1 if getattr(pcm,'applied_speed',None) is not None else speed
    return len(pcm)/(2*getattr(pcm,'sample_rate',8000)*factor)

def pcm16_levels(pcm: bytes) -> tuple[int, int, bool]:
    from _userio_core import voice_pcm16_levels

    return voice_pcm16_levels(pcm)


def is_digital_silence(pcm):
    """Only zero/constant DC/one-quantum variation; no loudness speech gate."""
    return pcm16_levels(pcm)[2]


def _require_real_pcm(pcm: bytes, tag: str, text: str = "") -> bytes:
    # 2026-09-27: reject degenerate stub audio (Qwen used to emit 0.1-1s
    # stubs for long texts). Short words can legitimately last less than
    # one second; energy checks still reject silence. Keep a text-scaled
    # floor for long answers without rejecting audible short replies.
    floor = 30000
    if text:
        floor = max(3200, min(60000, len(text) * 450))
    # Preserve the original 8k duration/energy policy using a validation
    # copy. The native samples returned here reach atempo unchanged.
    checked=pcm
    rate=getattr(pcm,'sample_rate',8000)
    if rate != 8000:checked,_=resample_pcm16(pcm,rate,8000,None)
    if len(checked) < floor:
        raise ValueError(
            f"{tag}: stub audio ({len(checked) // 2} samples, floor {floor // 2})")
    if len(pcm) % 2:
        raise ValueError(f"{tag}: silent or invalid PCM")
    rms, peak, _ = pcm16_levels(checked)
    if rms < 50 or peak < 200:
        raise ValueError(f"{tag}: silent or invalid PCM")
    if len(checked) > 960000:
        raise ValueError(f'{tag}: voice PCM exceeds the 60-second buffer capacity')
    return pcm
