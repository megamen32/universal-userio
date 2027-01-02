"""Speech recognition consumer and incomplete-audio evidence."""

from __future__ import annotations

from pathlib import Path
import asyncio
import hashlib
import os
import re
import time
try:
    from universal_userio.voice.agentcall_call_quality import audio_measure, is_speech_for_us
except ModuleNotFoundError:
    from agentcall_call_quality import audio_measure, is_speech_for_us

from .audio_buffer import bounded_put
from .events import _log, safe_event


INCOMPLETE_STT_DIRECTORY = Path('/run/agentcall/incomplete-stt')

class HeardText(str):
    """Recognized words; `rough` when a small model stood in for the large one."""
    def __new__(cls, value, *, rough=False):
        item = super().__new__(cls, value)
        item.rough = rough
        return item


def heard_by_small_model(answer: dict) -> bool:
    served = str(answer.get("served_model") or "")
    return bool(served) and not served.startswith("large")


class RecognizedSpeech(str):
    def __new__(cls,value,ended_at,stt_seconds,oldest_at=None):
        item=super().__new__(cls,value);item.ended_at=ended_at;item.stt_seconds=stt_seconds
        item.rough=getattr(value,'rough',False)
        item.oldest_at=ended_at if oldest_at is None else oldest_at;return item

def explicit_voice_interrupt(text):
    return bool(re.search(r'\b(?:замолчи|прервись|не говори|останови (?:ответ|речь)|'
                          r'стоп(?:[.!?,]|$))', text.casefold()))


def retain_unrecognized_audio(pcm, call_id, sequence):
    """Private bounded evidence, never raw audio in an event/log/repository."""
    directory = INCOMPLETE_STT_DIRECTORY
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    rows = list(directory.glob('*.pcm'))
    if len(rows) >= 32 or sum(p.stat().st_size for p in rows) + len(pcm) > 20 * 1024 * 1024:
        raise RuntimeError('private incomplete STT evidence capacity exhausted')
    name = hashlib.sha256(str(call_id).encode()).hexdigest()[:32]
    path = directory / f'{name}-{sequence}.pcm'
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, 'wb') as handle:
        handle.write(pcm)
    return str(path)


async def recognize_remote_audio(utterances, recognized, pipeline, broker, call_id, peer_fields, stop_playback, *, interrupt_on_speech=False,
                                 ready=None):
    """Serial STT preserves capture order; it never competes with playback VAD."""
    sequence = 0
    carry = b''
    termination = 'call_closed'
    ended_at=None;oldest_at=None;stt_seconds=0.0;evidence_sequence=0
    async def incomplete(pcm,reason_code):
        nonlocal evidence_sequence
        evidence = ''
        reason = 'Не удалось распознать часть речи; аудио сохранено для проверки.'
        try:
            evidence = retain_unrecognized_audio(pcm, call_id, evidence_sequence)
        except Exception:
            reason = 'Не удалось распознать часть речи, и защищённый буфер её сохранения недоступен.'
        evidence_sequence+=1
        await broker.emit(safe_event('error', call_id, reason=reason,
            recoverable=True,
            incompleteReason=reason_code, unrecognizedBytes=len(pcm), retainedAudioRef=evidence,
            audioFingerprint=hashlib.sha256(pcm).hexdigest(), **peer_fields))
    try:
        while True:
            pcm = await utterances.get()
            if pcm is None:
                break
            try:
                nonspeech=getattr(pipeline,'is_digital_silence',None)
                if callable(nonspeech) and nonspeech(pcm):
                    # Proven digital silence is not UNKNOWN recognition. Exclude
                    # this chunk only, leaving uncertain carry and quiet speech.
                    continue
                at=getattr(pcm,'at',None)
                if carry and at is not None and ended_at is not None and at-ended_at-len(pcm)/16000 > 1.5:
                    # A later utterance must not decode old noise as new speech.
                    # Preserve the rejected audio; never drop it or retry a provider.
                    previous=carry
                    carry=b'';ended_at=oldest_at=None;stt_seconds=0.0
                    await incomplete(previous,'separated_utterance')
                # Own the current audio before cancellable STT work or limits.
                carry += pcm
                if at is not None:
                    ended_at=at if ended_at is None else max(ended_at,at)
                    oldest_at=at if oldest_at is None else min(oldest_at,at)
                if ready is not None:
                    await ready.wait()  # what he says while the model loads is kept and answered later
                stt_started=time.monotonic()
                try:
                    text = await asyncio.to_thread(pipeline.transcribe, carry)
                except Exception as error:
                    # A failed recognition is not a hangup: the caller's line is
                    # still open and the next utterance must still be answered.
                    # Report it, keep the audio as evidence and keep
                    # recognizing instead of tearing the whole call down.
                    _log(f'call={call_id} recognition failed={type(error).__name__}')
                    await incomplete(carry,'recognition_failed')
                    carry=b'';ended_at=oldest_at=None;stt_seconds=0.0
                    continue
                stt_seconds += time.monotonic()-stt_started
                if not text:
                    if len(carry) > 640000:
                        termination = 'buffer_saturated'
                        raise RuntimeError('unrecognized caller audio buffer saturated')
                    continue
                if len(text) > 8192:
                    raise RuntimeError('recognized caller text exceeds bounded capacity')
                if not is_speech_for_us(text, audio_measure(carry)):
                    # A recognizer phrase on near silence (2026-12-29 owner call):
                    # not a turn, no barge-in, and it does not keep the line up.
                    _log(f'call={call_id} ignored empty-audio phrase chars={len(text)}')
                    carry=b'';ended_at=oldest_at=None;stt_seconds=0.0
                    continue
                sequence += 1
                # A confirmed new turn supersedes queued old PCM before event
                # delivery yields. Native tools/history are never replayed.
                stop_playback.set()
                await broker.emit(safe_event('transcript_final', call_id, speaker='remote', text=text,
                                             utteranceSeq=sequence, **peer_fields))
                carry = b''
                await bounded_put(recognized,RecognizedSpeech(text,ended_at,stt_seconds,oldest_at), 'recognized caller', 1)
                ended_at=oldest_at=None;stt_seconds=0.0
            finally:
                finish = getattr(stop_playback, 'finish_utterance', None)
                if finish is not None:
                    finish()
    except asyncio.CancelledError:
        termination = 'cancelled'
        raise
    except Exception:
        if termination == 'call_closed':
            termination = 'recognition_failed'
        raise
    finally:
        if carry:
            await incomplete(carry,termination)
    await bounded_put(recognized, None, 'recognized caller', 1)
