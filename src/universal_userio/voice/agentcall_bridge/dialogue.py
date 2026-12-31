"""Dialogue loop for an admitted, media-ready call."""

from __future__ import annotations

import asyncio
from dataclasses import replace
import time

try:
    from universal_userio.voice.agentcall_call_quality import (
        QUIET_ASK_WORDS, QUIET_GOODBYE_WORDS, quiet_line_step,
    )
except ModuleNotFoundError:
    from agentcall_call_quality import QUIET_ASK_WORDS, QUIET_GOODBYE_WORDS, quiet_line_step

from .call_commands import ask_for_code, reasoning_command, reasoning_status_answer, remote_requests_hangup
from .events import _log, safe_event
from .provider import VoiceModelRefused
from .voice_turn import NativeTurnUnsettled, call_error_detail, native_failure_answer, stream_voice_turn


async def run_dialogue(
    *, writer, broker, call_id, config, call_config, turn_brain, speech,
    pipeline, fast_agent, access, code_entry, incoming, guest, qa, prepared,
    recognized, hung_up, stop_playback, peer_fields, native_secretary, acknowledgements,
):
    termination_reason = 'audio_socket_closed'
    external = callable(getattr(turn_brain, 'reply_stream_async', None))
    async def say(answer):
        stop_playback.clear()
        await stream_voice_turn(writer, broker, call_id, '', turn_brain, speech, hung_up, stop_playback,
                                peer_fields=peer_fields, fixed_answer=answer)

    idle_reprompted = False
    last_wait_word = time.monotonic()
    quiet_since, quiet_asked = time.monotonic(), False
    while not hung_up.is_set():
        jobs = access.read()['jobs'] if access is not None and turn_brain is fast_agent else []
        if jobs or getattr(code_entry, 'active', False):
            quiet_since = time.monotonic()  # a running command or a code being typed is not a quiet line
        quiet_action, quiet_wait = quiet_line_step(outgoing=not incoming, quiet_seconds=time.monotonic() - quiet_since,
                                                   asked=quiet_asked, busy=bool(jobs) or getattr(code_entry, 'active', False))
        if quiet_action in ('ask', 'hang_up') and recognized.empty():
            words = QUIET_ASK_WORDS if quiet_action == 'ask' else QUIET_GOODBYE_WORDS
            _log(f'call={call_id} quiet outgoing line: {quiet_action}')
            await say(words)
            pipeline.history.append({'role': 'assistant', 'content': words})
            if turn_brain is fast_agent:
                fast_agent.history.append(('ассистент', words))
            if quiet_action == 'hang_up':
                if not recognized.empty() and not hung_up.is_set():
                    quiet_since, quiet_asked = time.monotonic(), False
                    continue
                if not hung_up.is_set():
                    termination_reason = 'outgoing_quiet_timeout'
                break
            quiet_asked = True
            continue
        get_text = asyncio.create_task(recognized.get())
        closed = asyncio.create_task(hung_up.wait())
        timed_out = False
        text = None
        try:
            done, _ = await asyncio.wait((get_text, closed),
                                          timeout=6 if jobs else quiet_wait if quiet_action == 'wait' else config.idle_timeout_seconds,
                                          return_when=asyncio.FIRST_COMPLETED)
            if get_text not in done:
                timed_out = not hung_up.is_set()
            else:
                text = get_text.result()
        finally:
            for task in (get_text, closed):
                if not task.done():
                    task.cancel()
            await asyncio.gather(get_text, closed, return_exceptions=True)
        if timed_out and jobs and not hung_up.is_set():
            # Silence is normal while a command runs: ask how it is, then tell the outcome.
            try:
                answer = await asyncio.to_thread(fast_agent.check_command, jobs[0])
            except Exception as error:
                _log(f'call={call_id} command check failed={type(error).__name__}')
                answer = 'Не удалось узнать итог запущенной команды.'
            if answer:
                access.update(jobs=access.read()['jobs'][1:])
                await say(answer)
            elif time.monotonic() - last_wait_word > 45:
                await say('Ещё выполняется.')
            if answer or time.monotonic() - last_wait_word > 45:
                last_wait_word = time.monotonic()
            continue
        if timed_out and quiet_action != 'legacy':
            continue  # an outgoing call: quiet_line_step decides on the next pass
        if timed_out and not hung_up.is_set():
            # No recognized speech is not an explicit request to hang up.
            # Offer one recovery window, without lowering VAD thresholds,
            # asking the model to invent speech, or replaying any tool turn.
            prompt = ('Я пока не могу разобрать вашу речь. Повторите, пожалуйста.' if not idle_reprompted else
                      'Я всё ещё не могу разобрать вашу речь. Завершаю звонок; пожалуйста, позвоните ещё раз.')
            await broker.emit(safe_event('error',call_id,
                reason=('Речь собеседника не распознана за время ожидания; помощник просит повторить.' if not idle_reprompted else
                        'После повторной просьбы речь не распознана; помощник объясняет завершение звонка.'),
                idleTimeoutSeconds=config.idle_timeout_seconds,retryOffered=not idle_reprompted,
                recoverable=True,**peer_fields))
            _log(f'call={call_id} no recognized speech; reprompt={not idle_reprompted}')
            await stream_voice_turn(writer,broker,call_id,'',turn_brain,speech,
                hung_up,stop_playback,peer_fields=peer_fields,fixed_answer=prompt)
            pipeline.history.append({'role':'assistant','content':prompt})
            if turn_brain is fast_agent:
                fast_agent.history.append(('ассистент',prompt))
                if fast_agent.messages:
                    fast_agent.messages.append({'role':'assistant','content':[{'type':'text','text':prompt}]})
            if idle_reprompted:
                # A transcript delivered during the explanation still
                # belongs to this call; consume it on the next iteration.
                if not recognized.empty() and not hung_up.is_set():continue
                if not hung_up.is_set():termination_reason='no_recognized_speech_timeout'
                break
            idle_reprompted = True
            continue
        if text is None or hung_up.is_set():
            break
        idle_reprompted = False
        texts = [text]
        closed_after_turn = False
        while not recognized.empty():
            extra = recognized.get_nowait()
            if extra is None:
                closed_after_turn = True
                break
            texts.append(extra)
        text = '\n'.join(texts)
        origins=[item.ended_at for item in texts if getattr(item,'ended_at',None) is not None]
        oldest=[item.oldest_at for item in texts if getattr(item,'oldest_at',None) is not None]
        caller_timing={'ended_at':max(origins) if origins else None,'oldest_at':min(oldest) if oldest else (min(origins) if origins else None),
                       'stt_seconds':sum(getattr(item,'stt_seconds',0) for item in texts)}
        rough = any(getattr(item, 'rough', False) for item in texts)
        if access is not None:
            access.update(rough=rough)  # stays for the turn after the code, which is the phone's and not his
        if not external:
            _log(f"call={call_id} heard{' by the small model' if rough else ''}: {text[:120]}")
        end_requested = remote_requests_hangup(text)
        mode = None if guest or external else reasoning_command(text)
        mode_answer = ""
        if mode is not None:
            effort = (config.llm_reasoning_deep_effort if mode == "deep" else config.llm_reasoning_effort)
            call_config = replace(call_config, llm_reasoning_effort=effort)
            pipeline.config = call_config
            speech.config = call_config
            if turn_brain is fast_agent:
                fast_agent.config = call_config
            mode_answer = "Включил глубокий режим." if mode == "deep" else "Переключил на быстрый режим."
            _log(f"call={call_id} reasoning effort={effort} mode={mode}")
        elif not guest and not external:
            mode_answer = reasoning_status_answer(text, call_config.llm_reasoning_effort)
        if mode_answer:
            pipeline.history.extend(({"role": "user", "content": text}, {"role": "assistant", "content": mode_answer}))
            if turn_brain is fast_agent:
                fast_agent.history.extend((("пользователь", text), ("ассистент", mode_answer)))

        stop_playback.clear()
        fixed = 'Хорошо, завершаю звонок.' if end_requested else mode_answer
        if not fixed and prepared is not None and not (incoming or guest or qa):
            from noticeplace_voice_context import bound_investigation_answer
            fixed = await asyncio.to_thread(bound_investigation_answer, prepared.agent_context, text)
            if fixed:
                pipeline.history.extend(({'role': 'user', 'content': text},
                                         {'role': 'assistant', 'content': fixed}))
        try:
            await stream_voice_turn(writer, broker, call_id, text, turn_brain, speech,
                hung_up, stop_playback, peer_fields=peer_fields,
                fixed_answer=fixed,
                acknowledgement=(None if fixed or external or native_secretary and turn_brain is fast_agent
                                 else acknowledgements.next()),
                caller_timing=caller_timing)
            if (code_entry is not None and turn_brain is fast_agent and access.read()['wanted']
                    and await ask_for_code(access, code_entry, say, hung_up)):
                await stream_voice_turn(writer, broker, call_id,
                    '(это не владелец, а телефон) Код верный. Выполни то, о чём он просил.', turn_brain, speech,
                    hung_up, stop_playback, peer_fields=peer_fields)
        except NativeTurnUnsettled as error:
            _log(f'call={call_id} native turn unsettled; no replay: {call_error_detail(error)}')
            # The outstanding action may still finish. The rest of the
            # call can speak, but must never submit another native action.
            turn_brain = pipeline
            pipeline.history[0]['content'] += (
                '\nДо конца этого звонка инструменты недоступны. Отвечай по известным данным. '
                'Не обещай выполнять действия и не утверждай, что поручение выполнено.'
            )
            failure_answer = (native_failure_answer(error)
                              + ' Результат поручения не подтверждён. '
                              'Я его не повторяю.')
            await broker.emit(safe_event('error', call_id, reason=failure_answer,
                                          recoverable=True, nativeTurnOutcome='unknown', **peer_fields))
            if hung_up.is_set():
                break
            stop_playback.clear()
            await stream_voice_turn(writer, broker, call_id, '', turn_brain, speech,
                hung_up, stop_playback, peer_fields=peer_fields, fixed_answer=failure_answer)
            pipeline.history.append({'role': 'assistant', 'content': failure_answer})
        except Exception as error:
            if turn_brain is pipeline and not isinstance(error,VoiceModelRefused):
                raise
            _log(f'call={call_id} native turn failed; no replay: {type(error).__name__}: {str(error)[:160]}')
            refusal=isinstance(error,VoiceModelRefused)
            failure_answer=(('Сервис ограничил ответы помощника.' if error.status==429 else 'Сервис ответов помощника сейчас недоступен.')+
                            ' Сейчас не могу получить ответ; можно продолжить позже.' if refusal else
                            'Сейчас не удалось закончить ответ помощника. Выполненные действия не повторяю.')
            await stream_voice_turn(writer, broker, call_id, '', turn_brain, speech,
                hung_up, stop_playback, peer_fields=peer_fields,
                fixed_answer=failure_answer)
            if refusal:pipeline.history.append({'role':'assistant','content':failure_answer})
        quiet_since, quiet_asked = time.monotonic(), False  # real speech was answered: count quiet from here
        if end_requested or closed_after_turn:
            break
    return termination_reason
