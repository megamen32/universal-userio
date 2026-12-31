"""FFmpeg tempo process boundary and its warm spare pool."""

from __future__ import annotations

import asyncio
import os
import struct
import subprocess
import threading

from .events import _log
from .pcm import AUDIO_RATES, SpeechPCM, resample_pcm16


def tempo_pcm(pcm: bytes, speed: float, sample_rate: int = 8000) -> bytes:
    """One whole native-rate tempo pass, then render the transport's rate."""
    if sample_rate not in AUDIO_RATES.values():raise ValueError('unsupported transport audio rate')
    rate=getattr(pcm,'sample_rate',8000)
    applied=getattr(pcm,'applied_speed',None)
    if applied is not None and rate==sample_rate:return pcm
    if speed == 1.0 and rate == sample_rate:return pcm
    if not pcm or not any(pcm):
        factor=1 if applied is not None else speed
        return SpeechPCM(b'\0'*(max(2,int(len(pcm)*sample_rate/(rate*factor))//2*2) if pcm else 0),sample_rate,applied_speed=applied or speed)
    process = _tempo_process(rate, sample_rate, 'anull' if applied is not None else f'atempo={speed}')
    try:
        output, _ = process.communicate(pcm, timeout=TEMPO_SECONDS)
    except subprocess.TimeoutExpired:
        process.kill()
        process.communicate()
        raise
    if process.returncode or not output:
        raise RuntimeError('voice tempo processing failed')
    return SpeechPCM(output, sample_rate, applied_speed=applied or speed)


def live_tempo(pcm: bytes, speed: float, sample_rate: int) -> bytes:
    """The same during a call: speech at its own speed beats silence and a dropped call."""
    try:
        return tempo_pcm(pcm, speed, sample_rate)
    except (subprocess.TimeoutExpired, OSError, RuntimeError) as error:
        _log(f'speech keeps its own speed ({type(error).__name__})')
        applied = getattr(pcm, 'applied_speed', None)
        natural, _ = resample_pcm16(pcm, getattr(pcm, 'sample_rate', 8000), sample_rate, None)
        return SpeechPCM(natural, sample_rate, applied_speed=applied or speed)


TEMPO_SECONDS = 4
_TEMPO_SPARES: dict = {}


def _tempo_process(rate: int, sample_rate: int, change: str) -> subprocess.Popen:
    """A started ffmpeg, and the next one is started at once: from a busy disk its libraries take seconds to load."""
    key = rate, sample_rate, change

    def start():
        return subprocess.Popen(['ffmpeg', '-nostdin', '-hide_banner', '-loglevel', 'error',
            '-threads', '1', '-filter_threads', '1', '-filter_complex_threads', '1',
            '-f', 's16le', '-ar', str(rate), '-ac', '1', '-i', 'pipe:0',
            '-af', change, '-f', 's16le', '-ar', str(sample_rate), '-ac', '1', 'pipe:1'],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            env=dict(os.environ, OPENBLAS_NUM_THREADS='1', OMP_NUM_THREADS='1', MKL_NUM_THREADS='1'))

    spare = _TEMPO_SPARES.pop(key, None)
    process = spare if spare is not None and spare.poll() is None else start()

    def prepare():
        if key not in _TEMPO_SPARES:
            _TEMPO_SPARES[key] = start()
    threading.Thread(target=prepare, daemon=True).start()
    return process

async def keep_tempo_warm(speed: float, *, every: float = 60) -> None:
    """Keep ffmpeg in memory: on a busy disk its cold start takes minutes, not seconds."""
    sound = struct.pack("<800h", *([1000, -1000] * 400))
    while True:
        try:
            await asyncio.to_thread(tempo_pcm, SpeechPCM(sound, 24_000), speed)
        except Exception as error:
            _log(f"ffmpeg is cold ({type(error).__name__})")
        await asyncio.sleep(every)
