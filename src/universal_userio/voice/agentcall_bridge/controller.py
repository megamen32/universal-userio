"""Prepared-call control, admission and drain state."""

from __future__ import annotations

from pathlib import Path
from typing import Any
from typing import Mapping
import asyncio
import contextlib
import json
import os
import re
import threading
import time
import uuid

from .audiosocket import UUID_KIND, read_audiosocket_frame
from .call_speech import CallSpeech
from .config import BackendConfig
from .context import call_peer_snapshot, normalized_peer_digits, sanitize_agent_context
from .events import EventBroker, _log
from .pcm import SpeechPCM, resample_pcm16, wav_to_native_pcm
from .prepared import PreparedCall
from .prompt_bank import load_wait_prompts
from .prompts import GUEST_GREETING, OWNER_GREETING, READY_SPEECH
from .rtc_transport import RTCTransport
from .sip import SIPControl
from .speech_phrases import short_opening
from .session import handle_call
from .speech_pipeline import LocalSpeechPipeline
from .speech_text import text_for_speech
from .speech_warmup import hold_quietly


# REMOVE_AFTER 2027-03-28: retire the legacy Python call lifecycle controller implementation behind the Rust call owner;
# preserve its prepare/answer/stop contracts, cold/warm readiness, quiet-call limits and no-silence safety.
class CallController(CallSpeech, SIPControl, RTCTransport):
    """Prepare incident audio before asking Asterisk to place the call."""

    def __init__(
        self,
        config: BackendConfig,
        prepared_calls: dict[str, PreparedCall],
        *,
        synthesize=None,
        generate_opening=None,
        transcribe=None,
        originate=None,
        audio_port: int = 9092,
        event_broker: EventBroker | None = None,
    ) -> None:
        super().__init__(config, synthesize=synthesize or LocalSpeechPipeline(config).synthesize)
        self.prepared_calls = prepared_calls
        self.generate_opening = generate_opening or LocalSpeechPipeline(config).opening
        self.transcribe = transcribe or LocalSpeechPipeline(config).transcribe
        self.originate = originate or self._originate
        self.audio_port = audio_port
        self.event_broker = event_broker or EventBroker(Path('/run/agentcall/gatewayd.sock'))
        self.draining = False
        self.active_admissions = 0
        self.active_audio = 0

    def maintenance(self, action):
        if action == 'drain':
            self.draining = True
        elif action == 'open':
            self.draining = False
        elif action != 'status':
            raise ValueError('unsupported maintenance action')
        prepared = len(self.prepared_calls)
        return {'draining': self.draining, 'admissions': self.active_admissions,
                'audio': self.active_audio, 'prepared': prepared,
                'safe': self.draining and not (self.active_admissions or self.active_audio or prepared)}

    async def accept_maintenance(self, reader, writer):
        try:
            request = json.loads(await reader.readline())
            response = {'ok': True, **self.maintenance(request.get('action'))}
        except (ValueError, TypeError, AttributeError):
            response = {'ok': False, 'error': 'invalid_maintenance_request'}
        try:
            writer.write((json.dumps(response) + '\n').encode())
            await writer.drain()
        finally:
            writer.close()
            await writer.wait_closed()

    async def accept_audio(self, reader, writer):
        self.active_audio += 1
        handed_off = False
        try:
            first_frame = await read_audiosocket_frame(reader)
            kind, payload = first_frame
            if kind != UUID_KIND or len(payload) != 16:
                raise ValueError('AudioSocket did not send a UUID first')
            call_id = str(uuid.UUID(bytes=payload))
            questions = getattr(self, '_question_calls_instance', None)
            if questions is not None and questions.expects(call_id):
                handed_off = True
                await questions.attach(call_id, reader, writer)
                return
            if self.draining and call_id not in self.prepared_calls:
                return
            handed_off = True
            await handle_call(reader, writer, self.event_broker, self.config,
                              self.prepared_calls, first_frame=first_frame)
        finally:
            self.active_audio -= 1
            if not handed_off:
                writer.close()
                await writer.wait_closed()

    def _question_calls(self):
        """Owner question calls share this gateway's Asterisk line and AudioSocket."""
        if getattr(self, '_question_calls_instance', None) is None:
            try:
                from universal_userio.voice.agentcall_question_call import gateway_question_calls
            except ModuleNotFoundError:
                from agentcall_question_call import gateway_question_calls
            self._question_calls_instance = gateway_question_calls(self, resample_pcm16, os.environ)
        return self._question_calls_instance

    def _prune(self) -> None:
        # 2026-09-27: 300s -- a prepared entry must survive the 120s S21
        # guard wait plus dial time before AudioSocket consumes it.
        cutoff = time.time() - 300
        for call_id, prepared in list(self.prepared_calls.items()):
            if prepared.created_at < cutoff:
                self.prepared_calls.pop(call_id, None)

    def _warm_recognition(self, pcm: bytes, deadline: float) -> bool:
        """Wait until our own greeting is recognized. A small model may do it while the large one loads."""
        threading.Thread(target=hold_quietly, args=(max(1.0, deadline - time.monotonic()),), daemon=True).start()
        while True:
            try:
                if self.transcribe(pcm):
                    return True
                reason = "empty"
            except Exception as error:
                reason = type(error).__name__
            if time.monotonic() + 2 >= deadline:
                _log(f"recognition not ready before dialing ({reason})")
                return False
            time.sleep(2)

    async def prepare(
        self,
        message: str,
        *,
        context: str = "",
        agent_context: Mapping[str, Any] | None = None,
        repeat: int = 2,
    ) -> dict[str, Any]:
        self._prune()
        target = self.config.outbound_target.strip()
        account_ref, peer_ref = call_peer_snapshot(self.config.peer_account_ref, target)
        peer_label = '+' + normalized_peer_digits(target) if account_ref else ''
        # Validate the packaged acknowledgement before dialing, independently
        # of the live TTS engine used for the incident and later answers.
        wait_prompts = load_wait_prompts()
        message = " ".join(str(message).split()).strip()[:2000]
        context = " ".join(str(context).split()).strip()[:4000]
        agent_context = sanitize_agent_context(agent_context)
        if self.config.fast_agent_enabled and not agent_context.get('call_mode'):
            agent_context['call_mode'] = 'owner'  # this path dials one number only, the owner's
        if not message:
            raise ValueError("incident call message is empty")
        context = context or message
        original_message = message
        try:
            message = await asyncio.wait_for(
                asyncio.to_thread(self.generate_opening, message, context),
                timeout=self.config.request_timeout,
            )
            if not message or not message.strip():
                raise ValueError("empty opening")
            message = text_for_speech(message)[:600]
        except Exception as error:
            _log(f"opening generation failed ({type(error).__name__}); using incident text")
            message = original_message
        message = short_opening(message)
        if not message:
            raise ValueError("empty spoken opening")
        repeat = max(1, min(3, int(repeat)))
        try:
            pcm, attention_pcm = await asyncio.gather(
                self._synthesize_with_fallback(message),
                self._synthesize_with_fallback(self.config.attention_prompt),
            )
        except Exception as error:
            # 2026-09-26: MiniMax free-tier quota (status 2056) silently
            # cancelled EVERY emergency call. A static-greeting call still
            # rings and wakes the operator; the full text always rides the
            # Telegram page, so nothing is lost by falling back.
            fallback_wav = (
                Path(self.config.greeting_wav)
                if self.config.greeting_wav
                else Path(os.environ.get('AGENTCALL_ASSET_ROOT', '/usr/local/lib/agentcall')) / "greeting.wav"
            )
            if not fallback_wav.exists():
                raise
            _log("prepare: TTS FAILED, greeting.wav fallback engaged")
            pcm = self._require_real_pcm(
                wav_to_native_pcm(fallback_wav.read_bytes()), "static-greeting"
            )
            attention_pcm = pcm
            message = "Не удалось подготовить подробности голосом. Проверьте уведомление."
        _log(f"prepare ok: msg_pcm={len(pcm)} attn_pcm={len(attention_pcm)}")
        rate=getattr(pcm,'sample_rate',8000);applied=getattr(pcm,'applied_speed',None)
        gap = b"\x00\x00" * round(.4*rate/(applied or 1))
        greeting_pcm = await asyncio.to_thread(
            self._render_greeting, SpeechPCM(gap.join([pcm] * repeat),rate,applied))
        # Dial only when the caller can be heard. After the limit the call still
        # goes out: the spoken incident matters more than the conversation.
        started = time.monotonic()
        limit = float(os.environ.get("AGENTCALL_STT_WARM_SECONDS", "120"))
        ready = False
        if limit > 0:
            with contextlib.suppress(asyncio.TimeoutError):
                ready = await asyncio.wait_for(
                    asyncio.to_thread(self._warm_recognition, greeting_pcm, started + limit), timeout=limit)
        _log(f"before dialing: greeting={len(greeting_pcm)} recognition_ready={ready} "
             f"waited={time.monotonic() - started:.1f}s")
        call_id = str(uuid.uuid4())
        self.prepared_calls[call_id] = PreparedCall(
            greeting_text=message,
            greeting_pcm=greeting_pcm,
            attention_text=self.config.attention_prompt,
            attention_pcm=attention_pcm,
            context=context,
            agent_context=agent_context,
            created_at=time.time(),
            wait_prompts=wait_prompts,
            account_ref=account_ref,
            peer_ref=peer_ref,
            outbound_target=target,
            peer_label=peer_label,
        )
        try:
            await self.originate(call_id)
            # 2026-09-27: originate exiting 0 does not mean a session opened;
            # if the S21 peer died mid-dial the Local channel never reaches
            # AudioSocket. Wait briefly for handle_call to consume the entry;
            # if it never does, fail loudly so the delivery is not 'sent'.
            # Normal ringing can exceed fifteen seconds. Keep the prepared
            # incident until the gateway's 60-second dial window has closed.
            for _ in range(70):
                if call_id not in self.prepared_calls:
                    break
                await asyncio.sleep(1.0)
            if call_id in self.prepared_calls:
                raise RuntimeError(
                    "originate produced no AudioSocket session "
                    "(S21 peer window closed mid-dial)"
                )
        except Exception:
            self.prepared_calls.pop(call_id, None)
            raise
        return {"ok": True, "receipt_id": call_id, "call_id": call_id}

    async def accept(
        self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter, *, incoming_only=False
    ) -> None:
        if self.draining:
            try:
                writer.write(b'{"ok":false,"error":"voice_admission_draining"}\n')
                await writer.drain()
            finally:
                writer.close()
                await writer.wait_closed()
            return
        self.active_admissions += 1
        try:
            await self._accept_admitted(reader, writer, incoming_only=incoming_only)
        finally:
            self.active_admissions -= 1

    async def _accept_admitted(
        self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter, *, incoming_only=False
    ) -> None:
        try:
            request = json.loads((await reader.readline()).decode())
            if incoming_only and request.get('action') != 'prepare_incoming':
                raise ValueError('The incoming socket only prepares incoming calls')
            if request.get('action') in {'question_call', 'question_call_probe'}:
                await self._question_calls().serve(request, reader, writer)
                return
            if request.get('action') == 'matrix_transport':
                await self.stream_matrix_transport(request, reader, writer)
                return
            if request.get('action') == 'matrix_answer_transport':
                await self.stream_matrix_answer_transport(request, reader, writer)
                return
            if request.get('action') == 'telegram_transport':
                await self.stream_telegram_transport(request, reader, writer)
                return
            if request.get("action") == "prepare_incoming":
                result = self.prepare_incoming(
                    str(request.get("caller_number") or ""), host_route_admitted=incoming_only,
                )
            else:
                result = await self.prepare(
                    str(request.get("message") or ""),
                    context=str(request.get("context") or ""),
                    agent_context=request.get("agent_context"),
                    repeat=int(request.get("repeat") or 2),
                )
            response = result
        except Exception as error:
            response = {"ok": False, "error": f"{type(error).__name__}: {error}"}
        try:
            writer.write((json.dumps(response, ensure_ascii=False) + "\n").encode())
            await writer.drain()
        except (BrokenPipeError, ConnectionResetError):
            pass
        finally:
            writer.close()
            try:
                await writer.wait_closed()
            except (BrokenPipeError, ConnectionResetError):
                pass

    async def accept_incoming(self, reader, writer):
        await self.accept(reader, writer, incoming_only=True)

    def prepare_incoming(self, caller: str, *, host_route_admitted: bool = False) -> dict[str, Any]:
        expected = normalized_peer_digits(self.config.outbound_target)
        owner = len(expected) >= 8 and normalized_peer_digits(caller) == expected
        dot = None
        named_dot_route = False
        if owner:
            from agentcall_dot import phone_dot
            dot = phone_dot()
        elif (host_route_admitted and os.environ.get("AGENTCALL_PHONE_DOT_MAP")
              and re.fullmatch(r"\+?[0-9 ()-]+", caller)):
            # Only the host-only incoming socket may select a named route.
            from agentcall_dot import named_phone_dot
            dot = named_phone_dot(normalized_peer_digits(caller))
            named_dot_route = dot is not None
        account_ref, peer_ref = call_peer_snapshot(self.config.peer_account_ref, caller)
        peer_label = '+' + normalized_peer_digits(caller) if account_ref else ''
        self._prune()
        greeting = (
            OWNER_GREETING if owner else GUEST_GREETING
        )
        greeting_wav = Path(self.config.incoming_greeting_wav)
        if not owner:
            greeting_wav = greeting_wav.with_name('incoming-guest-greeting.wav')
        pcm = READY_SPEECH.get(text_for_speech(greeting)) or self._require_real_pcm(
            wav_to_native_pcm(greeting_wav.read_bytes()), 'incoming-greeting', greeting)
        wait_prompts = load_wait_prompts()
        call_id = str(uuid.uuid4())
        self.prepared_calls[call_id] = PreparedCall(
            greeting, pcm, '', b'\x00\x00' * 160,
            'Владелец сам позвонил личному помощнику. Выясни его задачу, не предполагай цель звонка.' if owner else '',
            sanitize_agent_context({'call_mode':'incoming' if owner else 'incoming_guest'}), time.time(), wait_prompts,
            account_ref=account_ref, peer_ref=peer_ref,
            peer_label=peer_label, host_answered_incoming=True, dot=dot,
            named_dot_route=named_dot_route,
        )
        _log(f"incoming prepared call={call_id} mode={'owner' if owner else 'guest'}")
        return {'ok':True, 'call_id':call_id}
