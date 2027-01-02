"""Bounded audio capture, VAD and turn ownership."""

from __future__ import annotations

from collections import deque
import asyncio
import time

from .config import BackendConfig

from .pcm import pcm16_levels


class TurnDetector:
    def __init__(
        self,
        *,
        threshold: int = 240,
        start_frames: int = 2,
        soft_threshold: int = 80,
        soft_start_frames: int = 15,
        end_silence_frames: int = 35,
        max_frames: int = 600,
    ):
        self.threshold = threshold
        self.start_frames = start_frames
        self.soft_threshold = soft_threshold
        self.soft_start_frames = soft_start_frames
        self.end_silence_frames = end_silence_frames
        self.max_frames = max_frames
        self.pre_roll: deque[bytes] = deque(maxlen=max(10, soft_start_frames))
        self.frames: list[bytes] = []
        self.loud_frames = 0
        self.soft_loud_frames = 0
        self.silent_frames = 0
        self.started = False

    def reset(self) -> None:
        self.pre_roll.clear()
        self.frames.clear()
        self.loud_frames = 0
        self.soft_loud_frames = 0
        self.silent_frames = 0
        self.started = False

    def push(self, pcm: bytes) -> bytes | None:
        level, _, _ = pcm16_levels(pcm)
        loud = level >= self.threshold
        soft_loud = level >= self.soft_threshold
        if not self.started:
            self.pre_roll.append(pcm)
            self.loud_frames = self.loud_frames + 1 if loud else 0
            self.soft_loud_frames = (
                self.soft_loud_frames + 1 if soft_loud else 0
            )
            if (
                self.loud_frames >= self.start_frames
                or self.soft_loud_frames >= self.soft_start_frames
            ):
                self.started = True
                self.frames.extend(self.pre_roll)
            return None
        self.frames.append(pcm)
        self.silent_frames = 0 if soft_loud else self.silent_frames + 1
        if self.silent_frames >= self.end_silence_frames or len(self.frames) >= self.max_frames:
            utterance = b"".join(self.frames[:-self.silent_frames] if self.silent_frames else self.frames)
            self.reset()
            return utterance
        return None


def build_turn_detector(config: BackendConfig) -> TurnDetector:
    frame_seconds = 0.02
    end_silence_frames = max(1, round(config.end_silence_seconds / frame_seconds))
    soft_start_frames = max(
        1, round(config.vad_soft_start_seconds / frame_seconds)
    )
    return TurnDetector(
        threshold=config.vad_threshold,
        soft_threshold=config.vad_soft_threshold,
        soft_start_frames=soft_start_frames,
        end_silence_frames=end_silence_frames,
    )

def clear_audio_queue(queue: asyncio.Queue[bytes | None]) -> None:
    while not queue.empty():
        queue.get_nowait()


async def bounded_put(queue, value, label, timeout=30):
    try:
        await asyncio.wait_for(queue.put(value), timeout=timeout)
    except asyncio.TimeoutError:
        raise RuntimeError(f'{label} buffer saturated; no silent speech loss') from None


class CapturedPCM(bytes):
    def __new__(cls,value,at):
        item=super().__new__(cls,value);item.at=at;return item

class TurnPlaybackGate(asyncio.Event):
    """Hold new reply chunks from VAD start through serial speech recognition.

    The Event remains the confirmed-speech stop latch. A VAD candidate holds
    pending output without barge-in; empty/noise recognition releases the hold.
    """
    def __init__(self):
        super().__init__()
        self.pending = 0
        self.resolved = asyncio.Event()
        self.resolved.set()

    def begin_utterance(self):
        self.pending += 1
        self.resolved.clear()

    def finish_utterance(self):
        self.pending = max(0, self.pending - 1)
        if not self.pending:
            self.resolved.set()

    async def wait_for_resolution(self, hung_up):
        while self.pending and not self.is_set() and not hung_up.is_set():
            waits = [asyncio.create_task(event.wait()) for event in (self.resolved, self, hung_up)]
            try:
                await asyncio.wait(waits, return_when=asyncio.FIRST_COMPLETED)
            finally:
                for task in waits:
                    if not task.done():
                        task.cancel()
                await asyncio.gather(*waits, return_exceptions=True)


async def capture_remote_audio(audio_queue, utterances, detector, *, turn_gate=None):
    """One VAD owner, continuously active during greeting, thinking and speech."""
    last_voice_at=None
    while True:
        payload = await audio_queue.get()
        if payload is None:
            if detector.started and detector.frames:
                await bounded_put(utterances,CapturedPCM(b''.join(detector.frames),last_voice_at), 'caller utterance', 1)
            await bounded_put(utterances, None, 'caller utterance', 1)
            return
        if pcm16_levels(payload)[0] >= detector.soft_threshold:
            last_voice_at=getattr(payload,'at',time.monotonic())
        started = detector.started
        pcm = detector.push(payload)
        if not started and detector.started and turn_gate is not None:
            turn_gate.begin_utterance()
        if pcm:
            await bounded_put(utterances,CapturedPCM(pcm,last_voice_at), 'caller utterance', 1)
            last_voice_at=None

async def wait_for_utterance(
    queue: asyncio.Queue[bytes | None],
    detector: TurnDetector,
    hung_up: asyncio.Event,
    *,
    idle_timeout_seconds: float,
) -> bytes | None:
    """Return one remote turn, or stop a call that only carries silence."""
    deadline = time.monotonic() + idle_timeout_seconds
    while not hung_up.is_set():
        remaining = deadline - time.monotonic()
        if remaining <= 0 and not detector.started:
            return None
        try:
            payload = await asyncio.wait_for(
                queue.get(), timeout=max(0.001, remaining)
            )
        except asyncio.TimeoutError:
            return None
        if payload is None:
            return None
        utterance = detector.push(payload)
        if detector.started:
            deadline = time.monotonic() + idle_timeout_seconds
        if utterance:
            return utterance
    return None
