"""Paced audio playback and barge-in."""

from __future__ import annotations

import asyncio
import os
import time

from .audio_buffer import TurnDetector
from .audiosocket import pack_audiosocket_frame
from .config import DEFAULT_SPEECH_SPEED
from .pcm import AUDIO_RATES
from .tempo import live_tempo


async def send_pcm(writer: asyncio.StreamWriter, pcm: bytes) -> None:
    await send_pcm_stream(writer, iter((pcm,)), asyncio.Event())


def next_pcm_chunk(chunks) -> bytes | None:
    try:
        return next(chunks)
    except StopIteration:
        return None


async def send_pcm_stream(
    writer: asyncio.StreamWriter,
    chunks,
    hung_up: asyncio.Event,
    stop_playback: asyncio.Event | None = None,
    *, speed: float | None = None, on_first_pcm=None,
) -> None:
    sample_rate=getattr(writer,'sample_rate',8000)
    # RTC capture already waits for room in its finite playback queue. A
    # second relative sleep starves that queue by the write/capture overhead
    # every 20ms, producing gaps even before packets reach the network.
    transport_paces_audio=getattr(writer,'paces_audio',False) is True
    audio_kind=next(k for k,v in AUDIO_RATES.items() if v==sample_rate)
    frame_bytes = sample_rate*2//50
    pending = bytearray()
    iterator = iter(chunks)
    speed = float(os.getenv('AGENTCALL_SPEECH_SPEED', str(DEFAULT_SPEECH_SPEED))) if speed is None else speed
    next_frame_at=None
    async def send_frame(frame):
        nonlocal next_frame_at,on_first_pcm
        wait = getattr(stop_playback, 'wait_for_resolution', None)
        if wait is not None:
            await wait(hung_up)
        if hung_up.is_set() or (stop_playback and stop_playback.is_set()):
            return
        if not transport_paces_audio:
            now=time.monotonic()
            # A real synthesis/socket stall starts a fresh playback interval;
            # it must not release seconds of overdue audio in one burst.
            if next_frame_at is None or now-next_frame_at>.02:
                next_frame_at=now
        writer.write(pack_audiosocket_frame(audio_kind,frame))
        if on_first_pcm is not None:
            on_first_pcm()
            on_first_pcm=None
        await writer.drain()
        if not transport_paces_audio:
            next_frame_at+=.02
            # TCP drain supplies backpressure, not the playback clock. Account
            # for write/record/drain work and timer jitter inside each interval.
            await asyncio.sleep(max(0,next_frame_at-time.monotonic()))
    try:
        while not hung_up.is_set() and not (stop_playback and stop_playback.is_set()):
            chunk = await asyncio.to_thread(next_pcm_chunk, iterator)
            if chunk is None:
                break
            if getattr(chunk,'applied_speed',None) is None or getattr(chunk,'sample_rate',8000)!=sample_rate:
                chunk = await asyncio.to_thread(live_tempo, chunk, speed, sample_rate)
            pending.extend(chunk)
            while (
                len(pending) >= frame_bytes
                and not hung_up.is_set()
                and not (stop_playback and stop_playback.is_set())
            ):
                frame = bytes(pending[:frame_bytes])
                del pending[:frame_bytes]
                await send_frame(frame)
        if pending and not hung_up.is_set() and not (stop_playback and stop_playback.is_set()):
            frame = bytes(pending) + b"\x00" * (frame_bytes - len(pending))
            await send_frame(frame)
    finally:
        close = getattr(iterator, "close", None)
        if close is not None:
            close()
        finish_audio=getattr(writer,'finish_audio',None)
        if transport_paces_audio and finish_audio is not None:
            await finish_audio(should_stop=lambda: hung_up.is_set() or bool(stop_playback and stop_playback.is_set()))


async def wait_for_barge_in(
    queue: asyncio.Queue[bytes | None],
    detector: TurnDetector,
    hung_up: asyncio.Event,
    stop_playback: asyncio.Event,
    *, confirm_speech=None, candidate=None, confirmation_done=None,
) -> bytes | None:
    """Only confirmed speech interrupts production playback; noise is ignored."""
    while not hung_up.is_set():
        payload = await queue.get()
        if payload is None:
            return None
        utterance = detector.push(payload)
        if detector.started and confirm_speech is None:
            stop_playback.set()
        if utterance:
            if confirm_speech is not None:
                candidate[:] = [utterance]
                confirmation_done.clear()
                try:
                    confirmed = await confirm_speech(utterance)
                finally:
                    confirmation_done.set()
                if not confirmed:
                    candidate.clear()
                    continue
            stop_playback.set()
            return utterance
    return None


async def play_with_barge_in(
    writer: asyncio.StreamWriter,
    chunks,
    queue: asyncio.Queue[bytes | None],
    detector: TurnDetector,
    hung_up: asyncio.Event,
    *, confirm_speech=None,
) -> bytes | None:
    """Play one AI turn while concurrently listening for a remote interruption."""
    stop_playback = asyncio.Event()
    candidate = []
    confirmation_done = asyncio.Event()
    watcher = asyncio.create_task(
        wait_for_barge_in(queue, detector, hung_up, stop_playback,
                          confirm_speech=confirm_speech, candidate=candidate,
                          confirmation_done=confirmation_done)
    )
    try:
        await send_pcm_stream(writer, chunks, hung_up, stop_playback)
        if stop_playback.is_set():
            return await watcher
        if candidate:
            # Speech ending at the playback boundary must not be lost while
            # its recognition is in flight. The callback has a three-second cap.
            await confirmation_done.wait()
            if stop_playback.is_set():
                return await watcher
        return None
    finally:
        if not watcher.done():
            watcher.cancel()
            try:
                await watcher
            except asyncio.CancelledError:
                pass


async def play_attention_until_remote_audio(
    writer: asyncio.StreamWriter,
    attention_pcm: bytes,
    queue: asyncio.Queue[bytes | None],
    detector: TurnDetector,
    hung_up: asyncio.Event,
    *,
    min_play_seconds: float,
    max_hold_seconds: float = 30.0,
) -> bool:
    """Loop pre-generated filler until the answered party makes a sound."""
    stop_playback = asyncio.Event()
    arm_at = time.monotonic() + max(0, min_play_seconds)
    # 2026-09-26: a callee who picks up but stays SILENT would wait forever;
    # after max_hold_seconds of filler, speak the message anyway.
    hold_deadline = time.monotonic() + max(0, max_hold_seconds)

    async def wait_for_sound() -> bool:
        while not hung_up.is_set():
            try:
                payload = await asyncio.wait_for(queue.get(), timeout=1.0)
            except asyncio.TimeoutError:
                if time.monotonic() >= hold_deadline:
                    stop_playback.set()
                    return True
                continue
            if payload is None:
                return False
            if time.monotonic() >= hold_deadline:
                stop_playback.set()
                return True
            if time.monotonic() < arm_at:
                detector.reset()
                continue
            detector.push(payload)
            if detector.started:
                detector.reset()
                stop_playback.set()
                return True
        return False

    def repeat_attention():
        while True:
            yield attention_pcm

    watcher = asyncio.create_task(wait_for_sound())
    try:
        await send_pcm_stream(
            writer, repeat_attention(), hung_up, stop_playback
        )
        return await watcher
    finally:
        if not watcher.done():
            watcher.cancel()
            try:
                await watcher
            except asyncio.CancelledError:
                pass
