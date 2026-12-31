"""Single model-to-speech turn with playback and error receipts."""

from __future__ import annotations

import asyncio
import math
import os
import time

from .audio_buffer import bounded_put
from .config import DEFAULT_SPEECH_SPEED
from .events import _log, safe_event
from .pcm import pcm_playback_seconds
from .playback import send_pcm_stream
from .prompts import SILENCE_SECONDS, WAITING_WORDS
from .speech_phrases import SpeechPhrases, SpokenProgress
from .speech_text import text_for_speech
from .tempo import live_tempo


class NativeTurnUnsettled(RuntimeError):
    def __init__(self, message, *, details=None):
        super().__init__(message)
        self.details = dict(details or {})


def call_error_detail(error):
    """Describe an error and the cause that `from None` would hide."""
    detail = f"{type(error).__name__}: {error}"
    cause = getattr(error, "__context__", None)
    if cause is not None and isinstance(error, NativeTurnUnsettled):
        # The Secretary client masks the reason of an unsettled turn with
        # `from None`: the real cause is only reachable through the
        # implicit exception chain, so it is written out here.
        detail += f"; cause={type(cause).__name__}: {str(cause)[:200]}"
    return detail


def _bounded_voice_field(value, limit):
    return ' '.join(str(value or '').split())[:limit]


def native_failure_answer(error):
    """Speak the received transport fields without inventing an outcome."""
    details = getattr(error, 'details', {}) or {}
    kind = details.get('kind')
    if kind == 'http':
        code = details.get('code')
        status = details.get('status')
        parts = [f'Вернулась ошибка HTTP {code}' if code else 'Вернулась HTTP-ошибка']
        if status:
            parts.append(f'Статус: {_bounded_voice_field(status, 120)}')
        message = details.get('message')
        if message:
            parts.append(f'Сообщение: {_bounded_voice_field(message, 240)}')
        return '. '.join(parts) + '.'
    if kind == 'sdk':
        state = details.get('state')
        parts = ['Сервис вернул ошибку']
        if state:
            parts.append(f'состояние: {_bounded_voice_field(state, 80)}')
        status = details.get('status')
        if status:
            parts.append(f'статус: {_bounded_voice_field(status, 120)}')
        message = details.get('message') or details.get('text')
        if message:
            parts.append(f'сообщение: {_bounded_voice_field(message, 240)}')
        return '. '.join(parts) + '.'
    cause = getattr(error, '__context__', None)
    if isinstance(cause, TimeoutError):
        return 'Ответ от сервиса не пришёл вовремя. Тип ошибки: таймаут.'
    if cause is not None:
        return (f'Сервис вернул ошибку типа {type(cause).__name__}. '
                f'Сообщение: {_bounded_voice_field(cause, 240)}.')
    return f'Сервис вернул ошибку. Сообщение: {_bounded_voice_field(error, 240)}.'


class SpeechChunkBudget:
    """Size ready speech from observed render time and playable audio, not tokens."""
    def __init__(self):
        self.characters = 0
        self.duration = 0.0
        self.render_seconds = 0.0

    def observe(self, characters, duration, render_seconds):
        self.characters += characters
        self.duration += duration
        self.render_seconds = render_seconds

    def target_chars(self, coverage_seconds):
        rate = self.characters / max(.001, self.duration)
        # Enough speech to cover another serial render, growing with audio
        # already playing/ready. Bounds protect one finite synthesis request.
        return min(480, max(20, math.ceil(max(self.render_seconds, coverage_seconds) * rate)))


async def stream_voice_turn(writer, broker, call_id, text, brain, speech, hung_up, stop_playback,
                            *, peer_fields, acknowledgement=None, fixed_answer='',caller_timing=None):
    """Finite sentence/TTS pipeline; first PCM does not wait for the model tail."""
    phrases = asyncio.Queue(maxsize=8)
    audio = asyncio.Queue(maxsize=3)
    content_ready=asyncio.Event()
    loop = asyncio.get_running_loop()
    reply_stream = getattr(brain, 'reply_stream', None)
    async_reply_stream = getattr(brain, 'reply_stream_async', None) if not fixed_answer else None
    speed = getattr(getattr(speech, 'config', None), 'speech_speed', None)
    speech_open = True
    timing = {}
    turn_started=time.monotonic()
    chunk_budget = SpeechChunkBudget()
    queued_audio_seconds = 0.0
    current_audio_seconds = 0.0
    playback_end_at = 0.0
    async def enqueue_phrase(phrase):
        if not speech_open:
            return
        spoken = text_for_speech(phrase)
        if spoken:
            if isinstance(phrase, SpokenProgress):
                spoken = SpokenProgress(spoken)
            else:
                timing.setdefault('first_phrase', time.monotonic())
            await bounded_put(phrases, spoken, 'assistant phrase')

    def phrase_ready(phrase):
        asyncio.run_coroutine_threadsafe(enqueue_phrase(phrase), loop).result(timeout=35)

    def first_pcm_sent():
        if 'first_pcm' in timing:
            return
        timing['first_pcm'] = time.monotonic()
        first_text = ((getattr(brain,'stream_first_fact_at',None) or getattr(brain, 'stream_first_text_at', None)) if not fixed_answer else None)
        first_text = first_text or timing.get('first_phrase', timing['first_tts'])
        _log(f'call={call_id} voice_latency '
             f'first_text_to_tts_ms={max(0, (timing["first_tts"]-first_text)*1000):.1f} '
             f'first_tts_to_pcm_ms={(timing["first_pcm"]-timing["first_tts"])*1000:.1f} '
             f'first_text_to_pcm_ms={max(0, (timing["first_pcm"]-first_text)*1000):.1f}')
        if caller_timing and caller_timing.get('ended_at') is not None:
            _log(f'call={call_id} voice_latency '
                 f'utterance_end_to_pcm_ms={max(0,(timing["first_pcm"]-caller_timing["ended_at"])*1000):.1f} '
                 f'stt_ms={caller_timing["stt_seconds"]*1000:.1f} '
                 f'turn_to_pcm_ms={(timing["first_pcm"]-turn_started)*1000:.1f} '
                 f'oldest_input_to_pcm_ms={max(0,(timing["first_pcm"]-caller_timing.get("oldest_at",caller_timing["ended_at"]))*1000):.1f} '
                 f'answer_kind={"fixed" if fixed_answer else "fresh_noticeplace" if getattr(brain,"stream_first_fact_at",None) else "native"}')

    async def model():
        try:
            if fixed_answer:
                phrase_ready_async = text_for_speech(fixed_answer)
                timing.setdefault('first_phrase', time.monotonic())
                await bounded_put(phrases, phrase_ready_async, 'assistant phrase')
                return fixed_answer
            if callable(async_reply_stream):
                return await async_reply_stream(text, enqueue_phrase, hung_up)
            if callable(reply_stream):
                return await asyncio.to_thread(reply_stream, text, phrase_ready)
            answer = await asyncio.to_thread(brain.reply, text)
            timing.setdefault('first_phrase', time.monotonic())
            for phrase in SpeechPhrases().push(answer, final=True):
                await bounded_put(phrases, phrase, 'assistant phrase')
            return answer
        finally:
            await bounded_put(phrases, None, 'assistant phrase')

    async def wait_for_reply_start():
        wait = getattr(stop_playback, 'wait_for_resolution', None)
        if wait is not None:
            await wait(hung_up)

    def report_late_model_error(task):
        if not task.cancelled() and (error := task.exception()) is not None:
            _log(f'call={call_id} detached voice turn failed: {call_error_detail(error)}')

    async def tts():
        nonlocal queued_audio_seconds
        pending_phrase = None
        first = True
        try:
            while True:
                phrase = pending_phrase if pending_phrase is not None else await phrases.get()
                pending_phrase = None
                if phrase is None:
                    return
                if not speech_open or hung_up.is_set() or stop_playback.is_set():
                    continue
                finished = False
                is_progress = isinstance(phrase, SpokenProgress)
                if not first and not is_progress:
                    coverage = max(0.0, playback_end_at-time.monotonic()) + current_audio_seconds + queued_audio_seconds
                    target = chunk_budget.target_chars(coverage)
                    while len(phrase) < target and not phrases.empty():
                        following = phrases.get_nowait()
                        if following is None:
                            finished = True
                            break
                        if isinstance(following, SpokenProgress):
                            pending_phrase = following
                            break
                        if len(phrase)+1+len(following) > 480:
                            pending_phrase = following
                            break
                        phrase += ' ' + following
                timing.setdefault('progress_tts' if is_progress else 'first_tts', time.monotonic())
                render_started = time.monotonic()
                try:
                    pcm = await speech._synthesize_with_fallback(phrase)
                except Exception as error:
                    if not is_progress:
                        raise
                    _log(f'call={call_id} voice_progress_audio_unavailable type={type(error).__name__}')
                    continue  # Optional activity never cancels an admitted task.
                playback_speed=speed if speed is not None else float(os.getenv('AGENTCALL_SPEECH_SPEED',str(DEFAULT_SPEECH_SPEED)))
                output_rate=getattr(writer,'sample_rate',8000)
                pcm = await asyncio.to_thread(live_tempo, pcm, playback_speed, output_rate)
                duration = pcm_playback_seconds(pcm,playback_speed)
                chunk_budget.observe(len(phrase), duration, time.monotonic()-render_started)
                queued_audio_seconds += duration
                await bounded_put(audio, (phrase, pcm, duration), 'assistant audio')
                content_ready.set()
                first = False
                if finished:
                    return
        finally:
            await bounded_put(audio, None, 'assistant audio')

    async def company():
        """A minute of silence sounds like a dropped call: say now and then that the work goes on."""
        told = 0
        while not hung_up.is_set() and not stop_playback.is_set():
            await asyncio.sleep(0.5)
            quiet = time.monotonic() - max(turn_started, playback_end_at)
            if (quiet >= SILENCE_SECONDS and phrases.empty() and audio.empty()
                    and not current_audio_seconds and not queued_audio_seconds):
                phrases.put_nowait(SpokenProgress(WAITING_WORDS[told % len(WAITING_WORDS)]))
                told += 1
                await asyncio.sleep(SILENCE_SECONDS)

    model_task = asyncio.create_task(model())
    tts_task = asyncio.create_task(tts())
    company_task = asyncio.create_task(company()) if (callable(async_reply_stream) or callable(reply_stream)) and not fixed_answer else None
    if company_task is not None:
        model_task.add_done_callback(lambda _: company_task.cancel())
    try:
        await wait_for_reply_start()
        if acknowledgement and not hung_up.is_set() and not stop_playback.is_set():
            wait_text, wait_pcm = acknowledgement
            await broker.emit(safe_event('transcript_final', call_id, speaker='agent', text=wait_text, **peer_fields))
            # This phrase is the guaranteed audible acknowledgement for the
            # caller's completed turn. A fast model/TTS result must not erase
            # it; only new confirmed caller speech may interrupt playback.
            await send_pcm_stream(writer, iter((wait_pcm,)), hung_up, stop_playback, speed=speed)
        while True:
            item = await audio.get()
            if item is None:
                break
            phrase, pcm, duration = item
            queued_audio_seconds = max(0.0, queued_audio_seconds-duration)
            current_audio_seconds = duration
            await wait_for_reply_start()
            if not hung_up.is_set() and not stop_playback.is_set():
                await broker.emit(safe_event('transcript_final', call_id, speaker='agent', text=phrase,
                    **({'phase':'progress'} if isinstance(phrase,SpokenProgress) else {}), **peer_fields))
                def playback_started():
                    nonlocal playback_end_at, current_audio_seconds
                    current_audio_seconds = 0.0
                    playback_end_at = time.monotonic()+duration
                    if isinstance(phrase,SpokenProgress):
                        if 'progress_pcm' not in timing:
                            timing['progress_pcm'] = time.monotonic()
                            ended_at = (caller_timing or {}).get('ended_at') or turn_started
                            _log(f'call={call_id} voice_progress_latency '
                                 f'utterance_end_to_progress_pcm_ms={(timing["progress_pcm"]-ended_at)*1000:.1f}')
                    else:
                        first_pcm_sent()
                await send_pcm_stream(writer, iter((pcm,)), hung_up, stop_playback,
                                      speed=speed, on_first_pcm=playback_started)
                playback_end_at = time.monotonic()
            current_audio_seconds = 0.0
        await tts_task
        # Explicit interruption stops speech, not an admitted native MCP turn.
        return await model_task
    finally:
        speech_open = False
        if company_task is not None:
            company_task.cancel()
        # Release a callback already blocked on the finite assistant queue.
        # These are unsaid assistant fragments, never caller input or tools.
        for queue in (phrases, audio):
            while not queue.empty():
                queue.get_nowait()
        if not tts_task.done():
            tts_task.cancel()
        await asyncio.gather(tts_task, return_exceptions=True)
        if callable(async_reply_stream) and not model_task.done():
            # Unlike a synchronous assistant worker, this call owns the entire
            # async turn. Let its bounded Herder cleanup finish before returning.
            hung_up.set()
            await asyncio.gather(model_task, return_exceptions=True)
        if not model_task.done():
            deadline = max(35, getattr(getattr(brain, 'config', None), 'fast_agent_timeout', 25) + 5) + 2
            await asyncio.wait((model_task,), timeout=deadline)
        if not model_task.done():
            model_task.add_done_callback(report_late_model_error)
            if callable(reply_stream):
                raise NativeTurnUnsettled('Native turn did not settle before cleanup deadline') from None
            raise asyncio.TimeoutError('Voice reply did not settle before cleanup deadline') from None
        if not model_task.cancelled():
            model_error = model_task.exception()
            if isinstance(model_error, NativeTurnUnsettled):
                raise model_error

async def respond_after_ack(writer, broker, call_id, prompt, hung_up, prepare_answer, *, peer_fields=None):
    """Acknowledge heard speech while LLM and reply TTS run concurrently."""
    wait_text, pcm = prompt
    task = asyncio.create_task(prepare_answer())
    try:
        await broker.emit(safe_event(
            "transcript_final", call_id, speaker="agent", text=wait_text, **(peer_fields or {})
        ))
        _log(f"call={call_id} playing prepared acknowledgement: {wait_text}")
        await send_pcm_stream(writer, iter((pcm,)), hung_up)
        if hung_up.is_set():
            return None
        return await task
    finally:
        if not task.done():
            task.cancel()
        await asyncio.gather(task, return_exceptions=True)
