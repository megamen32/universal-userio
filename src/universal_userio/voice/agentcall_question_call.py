"""Owner question calls inside the one AgentCall phone gateway.

UserIO's question route asks this gateway, over the existing control socket,
to place one call: ``{"action": "question_call", ...}``. The gateway checks
the exclusive ``not_after`` with its own clock (before and after waiting for
the line), runs the same ``channel originate ... AudioSocket`` as incident
calls and waits for that call's AudioSocket on the shared listener. Then the
connection carries newline JSON steps: ``say`` (existing speech output),
``listen`` (one DTMF digit or one recognised utterance) and ``hangup``. Every
wait is bounded. Off by default (``AGENTCALL_QUESTION_CALLS=1``).

Replies: ``refused`` (nothing dialled), ``no_answer`` (no AudioSocket within
the ring window; a later one is hung up at once), ``answered`` or ``unknown``
(the originate itself failed, so whether it rang is not proven).
"""
from __future__ import annotations

import array
import asyncio
from dataclasses import dataclass
import json
import math
import re
import struct
import time
from typing import Any, Callable
import uuid

PROTOCOL = 'agentcall.question.v1'
CALL, PROBE = 'question_call', 'question_call_probe'
ACTIONS = frozenset({CALL, PROBE})
HANGUP, UUID, DTMF, AUDIO, ERROR = 0x00, 0x01, 0x03, 0x10, 0xFF
FRAME_BYTES = 320  # 20 ms of 8 kHz signed 16-bit mono
MAX_QUEUED_AUDIO = 1500
_E164 = re.compile(r'\+[1-9][0-9]{7,14}')


@dataclass(frozen=True)
class Settings:
    enabled: bool = False
    target_ref: str = ''
    target: str = ''
    ring_seconds: float = 45.0
    line_seconds: float = 120.0
    say_seconds: float = 30.0
    listen_seconds: float = 12.0
    transcribe_seconds: float = 15.0
    idle_seconds: float = 120.0
    frame_seconds: float = 0.02
    end_silence: float = 0.7
    max_utterance: float = 12.0
    voiced_rms: float = 200.0


@dataclass(frozen=True)
class Deps:
    originate: Callable[[list], Any]        # async; raises when Asterisk did not take the command
    synthesize: Callable[[str], Any]        # async; text -> 8 kHz PCM
    transcribe: Callable[[bytes], str]      # sync; 8 kHz PCM -> text
    line_ready: Callable[[], bool]
    clock: Callable[[], float] = time.time
    prepare_line: Callable[[float], None] | None = None  # sync; may wait for the line


def settings_from_env(env, target='') -> Settings:
    return Settings(enabled=str(env.get('AGENTCALL_QUESTION_CALLS', '')).strip() == '1',
                    target_ref=str(env.get('AGENTCALL_QUESTION_TARGET_REF', '')).strip(), target=str(target).strip())


# Pure rules.

def admission_refusal(request, settings: Settings, now: float) -> str:
    """Why this originate must not happen; '' when it may."""
    if not settings.enabled:
        return 'question_calls_disabled'
    try:
        uuid.UUID(str(request.get('call_id')))
    except ValueError:
        return 'invalid_call_id'
    if (not settings.target_ref or request.get('target_ref') != settings.target_ref
            or not _E164.fullmatch(settings.target)):
        return 'unknown_target'
    not_after = request.get('not_after')
    if type(not_after) not in (int, float) or not math.isfinite(not_after):
        return 'invalid_not_after'
    return 'not_after_passed' if now >= not_after else ''


def originate_command(call_id: str, target: str, port: int) -> list:
    """The same Asterisk originate the incident calls use."""
    return ['/usr/sbin/asterisk', '-rx',
            f'channel originate Local/{target}@gateway-outbound application AudioSocket {call_id},127.0.0.1:{port}']


def frame(kind: int, payload: bytes = b'') -> bytes:
    return bytes((kind,)) + struct.pack('!H', len(payload)) + payload


def rms(pcm: bytes) -> float:
    samples = array.array('h', pcm[:len(pcm) - len(pcm) % 2])
    return math.sqrt(sum(v * v for v in samples) / len(samples)) if samples else 0.0


@dataclass(frozen=True)
class Utterance:
    pcm: bytes = b''
    silence: float = 0.0


def endpoint(said: Utterance, chunk: bytes, settings: Settings) -> tuple[Utterance, bool]:
    """Add one audio chunk; True when the utterance has ended."""
    voiced = rms(chunk) >= settings.voiced_rms
    if not said.pcm and not voiced:
        return said, False
    said = Utterance(said.pcm + chunk, 0.0 if voiced else said.silence + len(chunk) / 16000)
    return said, said.silence >= settings.end_silence or len(said.pcm) / 16000 >= settings.max_utterance


def probe_view(settings: Settings, line_ready: bool) -> dict:
    able = settings.enabled and bool(settings.target_ref) and bool(_E164.fullmatch(settings.target)) and line_ready
    view = {'ok': True, 'protocol': PROTOCOL, 'question_call': able}
    if able:
        return {**view, 'not_after': True, 'say': True, 'listen': ['dtmf', 'speech']}
    return {**view, 'reason': 'disabled' if not settings.enabled else 'line_not_ready' if settings.target_ref
            and _E164.fullmatch(settings.target) else 'target_not_configured'}


# Effects.

async def _send(writer, message: dict) -> None:
    writer.write((json.dumps(message, ensure_ascii=False) + '\n').encode())
    await writer.drain()


async def _close(writer) -> None:
    try:
        writer.close()
        await writer.wait_closed()
    except (ConnectionError, OSError):
        pass


async def pump_audio(reader, inbox: asyncio.Queue, hung: asyncio.Event) -> None:
    """Read AudioSocket frames until the channel ends."""
    try:
        while True:
            header = await reader.readexactly(3)
            payload = await reader.readexactly(struct.unpack('!H', header[1:])[0])
            if header[0] == DTMF:
                inbox.put_nowait(('dtmf', payload.decode('ascii', 'ignore')[:1]))
            elif header[0] == AUDIO and inbox.qsize() < MAX_QUEUED_AUDIO:
                inbox.put_nowait(('audio', payload))
            elif header[0] in (HANGUP, ERROR):
                break
    except (asyncio.IncompleteReadError, ConnectionError, OSError):
        pass
    finally:
        hung.set()
        inbox.put_nowait(('hangup', b''))


class QuestionCalls:
    """Pending AudioSocket waits for question calls; the rest is functions."""

    def __init__(self, settings: Settings, deps: Deps, *, audio_port_of: Callable[[], int]):
        self.settings, self.deps, self.audio_port_of = settings, deps, audio_port_of
        from universal_userio.voice.agentcall_question_custody import create_question_custody
        self._custody = create_question_custody()
        self.pending: dict[str, tuple[int, asyncio.Future]] = {}

    def expects(self, call_id: str) -> bool:
        return self._custody.expects(call_id)

    async def attach(self, call_id: str, reader, writer) -> None:
        """Hand exactly one AudioSocket to its waiting call; a late one is hung up."""
        pending = self.pending.get(call_id)
        if (pending is None or pending[1].done()
                or not self._custody.claim_attachment(call_id, pending[0])):
            try:
                writer.write(frame(HANGUP))
                await writer.drain()
            except (ConnectionError, OSError):
                pass
            return await _close(writer)
        done = asyncio.get_running_loop().create_future()
        pending[1].set_result((reader, writer, done))
        await done

    async def serve(self, request: dict, reader, writer) -> None:
        try:
            if request.get('action') == PROBE:
                await _send(writer, await self.probe())
            else:
                await self.call(request, reader, writer)
        except (ConnectionError, OSError):
            pass
        finally:
            await _close(writer)

    async def probe(self) -> dict:
        try:
            line = await asyncio.wait_for(asyncio.to_thread(self.deps.line_ready), 10) is True
        except Exception:
            line = False
        return probe_view(self.settings, line)

    async def call(self, request: dict, control_reader, control) -> None:
        settings, deps = self.settings, self.deps
        refusal = admission_refusal(request, settings, deps.clock())
        if refusal:
            return await _send(control, {'event': 'refused', 'reason': refusal})
        call_id = str(uuid.UUID(str(request['call_id'])))
        not_after = float(request['not_after'])
        if deps.prepare_line is not None:
            wait = min(settings.line_seconds, not_after - deps.clock())
            await asyncio.to_thread(deps.prepare_line, max(0.0, wait))
            if deps.clock() >= not_after:
                return await _send(control, {'event': 'refused', 'reason': 'not_after_passed'})
        token = self._custody.reserve(call_id)
        if token is None:
            return await _send(control, {'event': 'refused', 'reason': 'duplicate_call_id'})
        waiter = asyncio.get_running_loop().create_future()
        self.pending[call_id] = (token, waiter)
        try:
            try:
                await deps.originate(originate_command(call_id, settings.target, self.audio_port_of()))
            except Exception:
                return await _send(control, {'event': 'unknown', 'reason': 'originate_failed'})
            try:
                audio_reader, audio, done = await asyncio.wait_for(asyncio.shield(waiter), settings.ring_seconds)
            except asyncio.TimeoutError:
                return await _send(control, {'event': 'no_answer'})
            await self.converse(control_reader, control, audio_reader, audio)
        finally:
            # Release the exact reservation, not the UUID's possible future
            # generation. Even an uncertain originate may have attached its
            # stream before failing or being cancelled; close that owned stream.
            try:
                if self.pending.get(call_id) == (token, waiter):
                    self.pending.pop(call_id)
                if not self._custody.finish(call_id, token):
                    raise RuntimeError('question call custody lost')
            finally:
                if waiter.done() and not waiter.cancelled():
                    _, audio, done = waiter.result()
                    try:
                        try:
                            audio.write(frame(HANGUP))
                            await audio.drain()
                        except (ConnectionError, OSError):
                            pass
                    finally:
                        try:
                            await _close(audio)
                        finally:
                            if not done.done():
                                done.set_result(None)
                else:
                    waiter.cancel()

    async def converse(self, control_reader, control, audio_reader, audio) -> None:
        inbox, hung = asyncio.Queue(), asyncio.Event()
        pump = asyncio.get_running_loop().create_task(pump_audio(audio_reader, inbox, hung))
        try:
            await _send(control, {'event': 'answered'})
            while True:
                line = await asyncio.wait_for(control_reader.readline(), self.settings.idle_seconds)
                if not line:
                    return
                command = json.loads(line)
                op = command.get('op') if isinstance(command, dict) else None
                if op == 'say':
                    reply = await self.say(str(command.get('text') or ''), audio, hung)
                elif op == 'listen':
                    reply = await self.listen(inbox, hung)
                elif op == 'hangup':
                    return await _send(control, {'event': 'ended'})
                else:
                    return await _send(control, {'event': 'error', 'reason': 'unsupported_step'})
                await _send(control, reply)
        except (asyncio.TimeoutError, ValueError, ConnectionError, OSError):
            return
        finally:
            pump.cancel()

    async def say(self, text: str, audio, hung: asyncio.Event) -> dict:
        if hung.is_set():
            return {'event': 'hangup'}
        try:
            from universal_userio.voice.agentcall_playback_transport import create_playback_packetizer
            packetizer = create_playback_packetizer(8000, AUDIO, FRAME_BYTES, frame, pad_final=False)
            pcm = await asyncio.wait_for(self.deps.synthesize(text), self.settings.say_seconds)
            packetizer.push(pcm)
        except Exception:
            return {'event': 'error', 'reason': 'speech_output_failed'}
        for start in range(0, len(pcm), FRAME_BYTES):
            if hung.is_set():
                return {'event': 'hangup'}
            packet = packetizer.next_packet()
            if packet is None and len(pcm) - start < FRAME_BYTES:
                packet = packetizer.finish_packet()
            if packet is None:
                raise ValueError('question playback packet missing')
            audio.write(packet)
            await audio.drain()
            await asyncio.sleep(self.settings.frame_seconds)
        return {'event': 'said'}

    async def listen(self, inbox: asyncio.Queue, hung: asyncio.Event) -> dict:
        """One DTMF digit, one recognised utterance, silence or hangup; bounded."""
        loop = asyncio.get_running_loop()
        from universal_userio.voice.agentcall_question_listen import create_question_utterance
        deadline = loop.time() + self.settings.listen_seconds
        said = create_question_utterance(Utterance, endpoint, self.settings)
        while not (hung.is_set() and inbox.empty()):
            try:
                kind, data = await asyncio.wait_for(inbox.get(), deadline - loop.time())
            except asyncio.TimeoutError:
                break
            if kind == 'hangup':
                inbox.put_nowait((kind, data))  # stays hung up for the next step
                return {'event': 'hangup'}
            if kind == 'dtmf':
                if data:
                    return {'event': 'input', 'method': 'dtmf', 'value': data}
                # An empty/non-ASCII digit from the existing wire decoder
                # is no input, not a PCM frame.
                continue
            pcm = said.push(data)
            if pcm is not None:
                text = await self.recognise(pcm)
                if text:
                    return {'event': 'input', 'method': 'speech', 'value': text}
        if hung.is_set() and inbox.empty():
            return {'event': 'hangup'}
        remaining = said.pending_pcm()
        text = await self.recognise(remaining) if remaining else ''
        return {'event': 'input', 'method': 'speech', 'value': text} if text else {'event': 'silence'}

    async def recognise(self, pcm: bytes) -> str:
        try:
            text = await asyncio.wait_for(asyncio.to_thread(self.deps.transcribe, pcm),
                                          self.settings.transcribe_seconds)
        except Exception:
            return ''
        return text.strip() if isinstance(text, str) else ''


# Production wiring over the running CallController (no second gateway).

def gateway_question_calls(controller, resample, env) -> QuestionCalls:
    async def originate(argv):
        process = await asyncio.create_subprocess_exec(*argv, stdout=asyncio.subprocess.PIPE,
                                                       stderr=asyncio.subprocess.PIPE)
        try:
            await asyncio.wait_for(process.communicate(), timeout=60)
        except asyncio.TimeoutError:
            process.kill()
            raise RuntimeError('Asterisk originate timed out')
        if process.returncode != 0:
            raise RuntimeError('Asterisk originate failed')

    async def synthesize(text):
        pcm = await controller._synthesize_with_fallback(text)
        rate = getattr(pcm, 'sample_rate', 8000)
        return bytes(pcm) if rate == 8000 else bytes(resample(bytes(pcm), rate, 8000, None)[0])

    settings = settings_from_env(env, controller.config.outbound_target)
    deps = Deps(originate=originate, synthesize=synthesize, transcribe=controller.transcribe,
                line_ready=controller._s21_registered,
                prepare_line=lambda seconds: controller._ensure_s21_registered(timeout_s=seconds))
    return QuestionCalls(settings, deps, audio_port_of=lambda: controller.audio_port)

