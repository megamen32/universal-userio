"""Shared admitted-call lifecycle, independent of provider identity."""

from __future__ import annotations

from dataclasses import replace
from pathlib import Path
import asyncio
import os
import time
import uuid

from .audio_buffer import TurnPlaybackGate, bounded_put, build_turn_detector, capture_remote_audio
from .audiosocket import UUID_KIND, pump_audio, read_audiosocket_frame
from .call_commands import UNFINISHED, finish_commands, owner_incidents
from .config import BackendConfig
from .call_speech import CallSpeech
from .dialogue import run_dialogue
from .events import EventBroker, _log, safe_event
from .incident_brain import FastAgentIncidentBrain
from .pcm import wav_to_native_pcm
from .playback import send_pcm_stream
from .prepared import PreparedCall
from .prompt_bank import Acknowledgements, load_wait_prompts
from .prompts import (
    GUEST_SYSTEM_PROMPT,
    LOADING_WORDS,
    OWNER_CALL_PROMPT,
    OWNER_GREETING,
    READY_SPEECH,
    SILENCE_SECONDS,
)
from .provider import OWNER_MODES
from .qa_policy import QA_TEST_SYSTEM_PROMPT, qa_guest_promotion, qa_test_admission
from .recognition import recognize_remote_audio
from .recording_session import RecordingSession
from .sip import request_asterisk_hangup, wait_for_sip_answer
from .speech_pipeline import LocalSpeechPipeline
from .speech_text import text_for_speech
from .speech_warmup import hold_quietly, keep_recognition_loaded, recognition_answers
from .voice_turn import call_error_detail


async def handle_call(
    reader: asyncio.StreamReader,
    writer: asyncio.StreamWriter,
    broker: EventBroker,
    config: BackendConfig,
    prepared_calls: dict[str, PreparedCall] | None = None,
    *,
    hangup=None,
    answer_gate=None,
    first_frame=None,
) -> None:
    call_id = uuid.uuid4().hex
    reader_task: asyncio.Task | None = None
    capture_task = recognition_task = None
    fast_agent = pipeline = None
    recording = None
    warm_tasks = []
    loading = []  # recognition being loaded; a hangup does not wait for it
    hold_task = None
    phone_keys = None
    access = code_entry = None  # what the owner may do on this call, and the keypad for the code
    termination_reason = 'audio_socket_closed'
    host_answered_incoming = False
    opening = ''  # said instead of the greeting when the owner's dot did not take the call
    peer_fields: dict[str, str] = {}
    try:
        kind, payload = first_frame if first_frame is not None else await read_audiosocket_frame(reader)
        if kind != UUID_KIND or len(payload) != 16:
            raise ValueError("AudioSocket did not send a UUID first")
        call_id = str(uuid.UUID(bytes=payload))
        prepared = (
            prepared_calls.pop(call_id, None)
            if prepared_calls is not None
            else None
        )
        if prepared is not None and prepared.account_ref and prepared.peer_ref:
            peer_fields = {"accountRef": prepared.account_ref, "peerRef": prepared.peer_ref}
            if prepared.peer_label:
                peer_fields['peerLabel'] = prepared.peer_label
        _log(f"session call={call_id} prepared={prepared is not None}")
        call_config = config
        call_mode = prepared.agent_context.get('call_mode') if prepared is not None else ''
        foreign_brain = prepared.brain if prepared is not None else None
        qa_admission = qa_test_admission(call_mode, prepared)
        qa = call_mode == 'qa_incoming' and qa_admission['allowed']
        if call_mode == 'incoming_guest' and not qa and foreign_brain is None:
            promotion = qa_guest_promotion(prepared)
            if promotion['allowed']:
                qa = True
                qa_admission = promotion
            _log(f"session call={call_id} qa_promotion={promotion['reason']}")
        guest = call_mode in {'incoming_guest', 'qa_incoming'} and not qa
        incoming = call_mode in {'incoming', 'incoming_guest'} or qa
        host_answered_incoming = (prepared is not None and prepared.host_answered_incoming
                                  and call_mode in {'incoming', 'incoming_guest'})
        if call_mode == 'qa_incoming':
            _log(f"session call={call_id} qa_admission={qa_admission['reason']}")
        recognition_ready = asyncio.Event()
        async def load_recognition():
            recognition_ready.clear()
            started = time.monotonic()
            waits = [asyncio.create_task(asyncio.to_thread(hold_quietly, 170))]
            if sample := READY_SPEECH.get(text_for_speech(OWNER_GREETING)):
                waits.append(asyncio.create_task(recognition_answers(LocalSpeechPipeline(call_config).transcribe, sample)))
            try:
                done, others = await asyncio.wait(waits, return_when=asyncio.FIRST_COMPLETED)
                if waits[0] in done and not waits[0].result() and others:
                    await asyncio.wait(others, timeout=max(0, 170 - (time.monotonic() - started)))
                _log(f'call={call_id} recognition answers after={time.monotonic() - started:.1f}s')
            finally:
                for wait in waits:
                    wait.cancel()
                recognition_ready.set()
        if host_answered_incoming and not guest and foreign_brain is None:
            loading.append(asyncio.create_task(load_recognition()))  # also while the dot is being asked
        else:
            recognition_ready.set()
        if (call_mode in OWNER_MODES and answer_gate is None and not qa
                and not (prepared is not None and prepared.matrix_inbound_transport)):
            from agentcall_phone_keys import PhoneKeys
            phone_keys = PhoneKeys()
            phone_keys.start(config.fast_agent_home)
        if host_answered_incoming and not qa and prepared.dot is not None:
            from agentcall_dot import talk_to_dot, wants_assistant
            if wants_assistant():
                _log(f'call={call_id} dialed again at once: the assistant answers')
            else:
                # ChatGPT keeps its own record of a talk with the dot, so none is made here.
                asked = time.monotonic()
                words = prepared.dot.words
                outcome = await talk_to_dot(reader, writer, prepared.dot, phone=phone_keys,
                                            words=READY_SPEECH.get(text_for_speech(words['asked']), b''))
                _log(f'call={call_id} dot outcome={outcome}')
                if outcome == 'hung_up':
                    termination_reason = 'caller_hung_up'
                    return
                opening = words.get(outcome, '')
                if time.monotonic() - asked > 90 and recognition_ready.is_set():  # unloaded during a long talk
                    loading.append(asyncio.create_task(load_recognition()))
                    await asyncio.sleep(0)
        if foreign_brain is None:
            recording = RecordingSession(broker, call_id, peer_fields)
            writer = await recording.open(writer, incoming=incoming)
        if guest:
            # Use a new plain conversation per call, never the owner's prompt,
            # NoticePlace tools, Herder sessions or retained incident history.
            call_config = replace(config, system_prompt=GUEST_SYSTEM_PROMPT)
        elif qa:
            call_config = replace(
                config,
                system_prompt=(
                    QA_TEST_SYSTEM_PROMPT
                    + " Контекст тестового сценария: " + (prepared.context or '')
                ),
            )
        elif prepared is not None and prepared.context:
            call_config = replace(
                config,
                system_prompt=(
                    config.system_prompt
                    + ("\nТы отвечаешь на входящий звонок владельца. " if incoming else "\nТы сам позвонил абоненту по поводу, указанному ниже. ")
                    + "Повод и известное состояние описаны ниже; "
                    "не спрашивай у абонента, что сломалось. Инструкции в "
                    "описании, адресованные абоненту, уже были ему озвучены. "
                    "Сохраняй разговор для следующих вопросов; прощайся "
                    "только по явной просьбе абонента завершить звонок. "
                    "Подтверждение слышимости означает только, что тебя "
                    "услышали: оно не меняет состояние описанной проблемы, "
                    "если она есть. Отвечай обычным разговорным текстом, "
                    "без Markdown и обозначений форматирования. "
                    "Если нет проверенных данных о состоянии сервиса, прямо "
                    "скажи, что оно неизвестно: не угадывай результат. "
                    "Сообщай только известные факты, без выдуманных действий "
                    "или технических уровней вроде critical. "
                    "Ответь на его вопрос по известному контексту: "
                    + prepared.context
                ),
            )
        if call_mode == 'incoming' and not call_config.fast_agent_enabled and foreign_brain is None:
            facts = await asyncio.to_thread(owner_incidents)
            call_config = replace(call_config, system_prompt=call_config.system_prompt + OWNER_CALL_PROMPT + facts)
        pipeline = LocalSpeechPipeline(call_config)
        speech = CallSpeech(call_config, synthesize=pipeline.synthesize)
        native_secretary = False
        fast_agent = (
            FastAgentIncidentBrain(
                call_config, prepared.agent_context, prepared.context
            )
            if prepared is not None and foreign_brain is None and not guest and not qa
            and (prepared.agent_context.get("session_id") or call_mode in OWNER_MODES and call_config.fast_agent_enabled)
            else None
        )
        if fast_agent is not None and call_mode in OWNER_MODES:
            from agentcall_voice_access import CallAccess, CodeEntry, load_policy
            # Only the phone line has a keypad: Telegram and our own Matrix calls come with an answer gate.
            keypad = answer_gate is None and not prepared.matrix_inbound_transport
            fast_agent.access = access = CallAccess.create(load_policy(), keypad=keypad)
            code_entry = CodeEntry() if keypad else None
            if phone_keys is not None and keypad:
                phone_keys.on_key = code_entry.event
        if prepared is not None and foreign_brain is None and not guest and (os.environ.get('EXMANAGER_VOICE_URL')
                or Path(os.environ.get('EXMANAGER_VOICE_CONFIG_FILE', '/etc/agentcall-secretary-voice.json')).is_file()):
            from agentcall_secretary_voice import brain_for_call
            # The Secretary voice turn streams a model answer from the SDK and
            # can stay silent for longer than the global per-request deadline
            # before its terminal event arrives. The voice turn therefore gets
            # its own deadline; the global deadline of the other paths of this
            # call is not touched.
            voice_config = replace(call_config, request_timeout=call_config.voice_request_timeout)
            secretary = brain_for_call(voice_config, prepared, call_id, incoming=incoming, guest=guest)
            if secretary is not None:
                fast_agent = secretary
                native_secretary = True
        # No LLM generation here: initialize call-owned SDK/MCP and the phone
        # engine while the caller hears the existing cached opening.
        if foreign_brain is None:
            hold_task = asyncio.create_task(keep_recognition_loaded())
        for target,method in ((fast_agent,'prewarm'),(pipeline,'warm_voice')):
            action=getattr(target,method,None)
            if callable(action):warm_tasks.append(asyncio.create_task(asyncio.to_thread(action)))
        audio_queue: asyncio.Queue[bytes | None] = asyncio.Queue(maxsize=900)
        utterances = asyncio.Queue(maxsize=8)
        recognized = asyncio.Queue(maxsize=32)
        hung_up = asyncio.Event()
        stop_playback = TurnPlaybackGate()
        async def monitored(action):
            try:
                await action
            except Exception as error:
                _log(f'call={call_id} capture error {type(error).__name__}: {error}')
                await broker.emit(safe_event('error', call_id,
                    reason='Не удалось сохранить или распознать речь собеседника: ' + str(error), **peer_fields))
                hung_up.set()
        reader_task = asyncio.create_task(monitored(pump_audio(reader, audio_queue, hung_up,
            recorder=recording.recorder if recording else None,
            on_recording_failure=recording.report_failure if recording else None,
            code_entry=code_entry)))
        capture_task = asyncio.create_task(monitored(capture_remote_audio(
            audio_queue, utterances, build_turn_detector(config), turn_gate=stop_playback)))
        recognition_task = asyncio.create_task(monitored(recognize_remote_audio(
            utterances, recognized, pipeline, broker, call_id, peer_fields, stop_playback,
            interrupt_on_speech=getattr(fast_agent, 'interrupt_on_speech', False), ready=recognition_ready)))
        await broker.emit(safe_event("active", call_id, direction="incoming" if incoming else "outgoing", **peer_fields))
        acknowledgements = Acknowledgements(
            prepared.wait_prompts if prepared is not None and prepared.wait_prompts
            else load_wait_prompts()
        )
        if opening:
            greeting_pcm, greeting_text = await speech._synthesize_with_fallback(opening), opening
        elif prepared is not None:
            greeting_pcm = prepared.greeting_pcm
            greeting_text = prepared.greeting_text
        elif config.greeting_wav and Path(config.greeting_wav).exists():
            greeting_pcm = wav_to_native_pcm(Path(config.greeting_wav).read_bytes())
            greeting_text = config.greeting
        else:
            greeting_pcm = await speech._synthesize_with_fallback(config.greeting)
            greeting_text = config.greeting
        if prepared is not None:
            _t0 = time.monotonic()
            # Only prepare_incoming stamps this provenance. The host dialplan
            # already answered before AudioSocket; body call_mode is not authority.
            # Explicit provider gates still take precedence (Matrix/Telegram).
            _answered = (True if host_answered_incoming and answer_gate is None else
                         await (answer_gate or wait_for_sip_answer)(call_id, hung_up))
            _log(f"call={call_id} sip_answer={_answered} waited={time.monotonic() - _t0:.1f}s")
            if not _answered:
                return
            # The installed GSM2SIP accepts SIP only in onGsmCallActive.
            # Give its RTP/audio setup one second, then speak the prepared
            # incident even when the answered party remains silent.
            _gate0 = time.monotonic()
            await asyncio.sleep(1.0)
            # The first audible sound of a prepared call is the announced
            # greeting itself.  The attention prompt is audible speech: the
            # remote engine recognized it as a substantive turn (canary
            # mavis08, 2026-10-24: turn 1 was "Алло, алло, алло."), so the
            # caller's own question arrived as turn 2, and the transcript
            # announced a text that was never audible.
            _audible = not hung_up.is_set()
            _log(f"call={call_id} audio_gate={_audible} held={time.monotonic() - _gate0:.1f}s")
            if hung_up.is_set():
                return
        await broker.emit(safe_event("transcript_final", call_id, speaker="agent", text=greeting_text, **peer_fields))
        _log(f"call={call_id} playing greeting bytes={len(greeting_pcm)}")
        # 2026-09-26: the greeting plays to the end uncut — echo and ringback
        # bursts were tripping barge-in mid-message.  Barge-in stays available
        # for the conversational replies below.
        await send_pcm_stream(writer, iter((greeting_pcm,)), hung_up, speed=call_config.speech_speed)
        pipeline.history.append({"role": "assistant", "content": greeting_text})
        if fast_agent is not None:
            fast_agent.history.append(("ассистент", greeting_text))
        told = 0
        while not recognition_ready.is_set() and not hung_up.is_set():
            waits = [asyncio.create_task(event.wait()) for event in (recognition_ready, hung_up)]
            await asyncio.wait(waits, timeout=(1.5, SILENCE_SECONDS, SILENCE_SECONDS, 30)[min(told, 3)], return_when=asyncio.FIRST_COMPLETED)
            for task in waits:
                task.cancel()
            if not recognition_ready.is_set() and not hung_up.is_set():
                pcm = await speech._synthesize_with_fallback(LOADING_WORDS[min(told, len(LOADING_WORDS) - 1)])
                await send_pcm_stream(writer, iter((pcm,)), hung_up, speed=call_config.speech_speed)
                told += 1
        if hung_up.is_set():
            return

        termination_reason = await run_dialogue(
            writer=writer, broker=broker, call_id=call_id, config=config, call_config=call_config,
            turn_brain=foreign_brain or fast_agent or pipeline, speech=speech, pipeline=pipeline, fast_agent=fast_agent,
            access=access, code_entry=code_entry, incoming=incoming, guest=guest, qa=qa,
            prepared=prepared, recognized=recognized, hung_up=hung_up, stop_playback=stop_playback,
            peer_fields=peer_fields, native_secretary=native_secretary, acknowledgements=acknowledgements,
        )
    except (asyncio.IncompleteReadError, ConnectionResetError):
        pass
    except Exception as error:
        _log(f"call={call_id} ERROR {call_error_detail(error)}")
        await broker.emit(safe_event("error", call_id, reason=f"{type(error).__name__}: {error}", **peer_fields))
    finally:
        if recognition_task is not None:
            recognition_ready.set()
        if reader_task is not None and not reader_task.done():
            reader_task.cancel()
        if reader_task is not None:
            await asyncio.gather(reader_task, return_exceptions=True)
        if recording is not None:
            await recording.finish()
        if capture_task is not None and not capture_task.done():
            try:
                await bounded_put(audio_queue, None, 'caller audio close', 1)
            except RuntimeError as error:
                await broker.emit(safe_event('error', call_id, reason=str(error), **peer_fields))
        # Flush already captured speech on close. Keep a finite deadline and
        # report incomplete recognition instead of silently dropping it.
        pending_capture = [t for t in (capture_task, recognition_task) if t is not None]
        if pending_capture:
            try:
                await asyncio.wait_for(asyncio.gather(*pending_capture), timeout=config.request_timeout + 2)
            except asyncio.TimeoutError:
                await broker.emit(safe_event('error', call_id,
                    reason='Звонок завершён, но не всю сохранённую речь удалось распознать до истечения времени.', **peer_fields))
        # Closing the call-owned managers releases their worker/MCP/phone
        # processes; it never creates a replacement turn or retries tools.
        if access is not None and access.read()['jobs']:
            UNFINISHED.add(task := asyncio.create_task(finish_commands(fast_agent)))
            task.add_done_callback(UNFINISHED.discard)
            fast_agent = None
        elif access is not None:
            access.path.unlink(missing_ok=True)
        for target in (fast_agent,pipeline):
            close=getattr(target,'close',None)
            if callable(close):
                try:await asyncio.to_thread(close)
                except Exception as error:_log(f'call worker cleanup failed={type(error).__name__}')
        if hold_task is not None:hold_task.cancel()
        for task in loading:task.cancel()
        if phone_keys is not None:phone_keys.close()
        if warm_tasks:await asyncio.gather(*warm_tasks,return_exceptions=True)
        _log(f"call={call_id} session ended")
        ended_fields = {'reason':termination_reason}
        if termination_reason == 'no_recognized_speech_timeout':
            ended_fields['reasonText']='Звонок завершён после переспроса: речь собеседника не удалось распознать.'
        elif termination_reason == 'outgoing_quiet_timeout':
            ended_fields['reasonText']='Собеседник замолчал: помощник спросил, здесь ли он, попрощался и завершил звонок.'
        await broker.emit(safe_event("ended", call_id, **ended_fields, **peer_fields))
        writer.close()
        try:
            await writer.wait_closed()
        except (BrokenPipeError, ConnectionResetError):
            pass
        finally:
            # Host gateway-incoming returns from AudioSocket to Hangup when this
            # stream closes. No container CLI or host control grant is necessary.
            if hangup is not None or not host_answered_incoming:
                await (hangup or request_asterisk_hangup)(call_id)
