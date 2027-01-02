"""Shared AudioSocket framing and media input."""

from __future__ import annotations

from typing import Any
import asyncio
import struct
import time

from .audio_buffer import CapturedPCM, bounded_put
from .events import _log
from .pcm import AUDIO_RATES, resample_pcm16


AUDIO_KIND = 0x10

UUID_KIND = 0x01
HANGUP_KIND = 0x00

class BytesReader:
    def __init__(self, data: bytes):
        self._reader = asyncio.StreamReader()
        self._reader.feed_data(data)
        self._reader.feed_eof()

    async def readexactly(self, length: int) -> bytes:
        return await self._reader.readexactly(length)


def pack_audiosocket_frame(kind: int, payload: bytes = b"") -> bytes:
    return bytes((kind,)) + struct.pack("!H", len(payload)) + payload


async def read_audiosocket_frame(reader: Any, on_partial_audio=None) -> tuple[int, bytes]:
    header = await reader.readexactly(3)
    kind = header[0]
    length = struct.unpack("!H", header[1:])[0]
    try:
        return kind, await reader.readexactly(length)
    except asyncio.IncompleteReadError as error:
        if kind == AUDIO_KIND and on_partial_audio:on_partial_audio(error.partial)
        raise
    except asyncio.CancelledError:
        if kind == AUDIO_KIND and on_partial_audio:on_partial_audio(b'')
        raise

async def pump_audio(
    reader: asyncio.StreamReader,
    queue: asyncio.Queue[bytes | None],
    hung_up: asyncio.Event,
    *, recorder=None, on_recording_failure=None, code_entry=None,
) -> None:
    import array as _array
    _frames = 0
    _peak = 0
    input_resample = None
    archive_resample = None
    last_rate = None
    close_published = False
    def partial_audio(pcm):
        if recorder is not None:
            if len(pcm)>=2:recorder.incoming(pcm[:len(pcm)//2*2])
            recorder.fail('received_frame_incomplete')
            if on_recording_failure:on_recording_failure()
    try:
        while True:
            kind, payload = await read_audiosocket_frame(reader,partial_audio if recorder is not None else None)
            if kind == HANGUP_KIND:
                # Publish closure immediately so capture/STT can flush packets
                # already queued; waiting for handle_call's finalizer can lose
                # the last recognized turn behind the idle timeout.
                await bounded_put(queue, None, 'caller audio close', 1)
                close_published = True
                break
            rate = AUDIO_RATES.get(kind)
            if rate is None:
                continue
            if rate != last_rate:
                input_resample = archive_resample = None
                last_rate = rate
            if code_entry is not None and code_entry.active:
                # The code is for the phone alone: the recording and recognition get silence.
                code_entry.hear(payload if rate == 8000 else resample_pcm16(payload, rate, 8000, None)[0])
                payload = bytes(len(payload))
            if recorder is not None:
                archive_pcm=payload
                archive_rate=getattr(recorder,'sample_rate',8000)
                if rate!=archive_rate:
                    archive_pcm,archive_resample=resample_pcm16(payload,rate,archive_rate,archive_resample)
                recorder.incoming(archive_pcm)
                if on_recording_failure:on_recording_failure()
            if rate!=8000:
                payload,input_resample=resample_pcm16(payload,rate,8000,input_resample)
            _frames += 1
            try:
                _a = _array.array("h"); _a.frombytes(payload)
                _p = max((abs(x) for x in _a), default=0)
                if _p > _peak:
                    _peak = _p
            except Exception:
                pass
            if _frames % 250 == 0:
                _log(f"inbound frames={_frames} peak5s={_peak}")
                _peak = 0
            # Backpressure is bounded and visible. Never delete older speech.
            try:
                await asyncio.wait_for(queue.put(CapturedPCM(payload,time.monotonic())), timeout=1)
            except asyncio.TimeoutError:
                raise RuntimeError('caller audio buffer saturated; speech was not discarded') from None
    except (asyncio.IncompleteReadError, ConnectionResetError):
        pass
    finally:
        hung_up.set()
        if not close_published:
            try:
                await asyncio.wait_for(queue.put(None), timeout=1)
            except asyncio.TimeoutError:
                _log('caller audio buffer saturated at close')
