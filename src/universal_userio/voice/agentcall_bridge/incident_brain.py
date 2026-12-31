"""Per-call Fast Agent lifecycle and turn execution."""

from __future__ import annotations

from pathlib import Path
from typing import Any
from typing import Mapping
import hashlib
import json
import os
import re
import shlex
import subprocess
import threading
import time
import uuid

from .config import BackendConfig
from .context import sanitize_agent_context
from .events import _log
from .incident_cli import IncidentCLI
from .incident_prompts import IncidentPrompts
from .provider import (
    OWNER_MODES,
    VOICE_INSTRUCTION,
    VoiceProviderRouter,
    clean_fast_agent_answer,
    worker_environment,
    worker_python,
)
from .speech_text import text_for_speech


class FastAgentIncidentBrain(IncidentPrompts, IncidentCLI, VoiceProviderRouter):
    """Phone turns with Fast Agent's exported message and tool history."""

    def __init__(
        self,
        config: BackendConfig,
        agent_context: Mapping[str, str],
        call_context: str,
        *,
        runner=subprocess.run,
    ) -> None:
        super().__init__(config)
        self.agent_context = sanitize_agent_context(agent_context)
        self.call_context = " ".join(str(call_context).split())[:4000]
        self.runner = runner
        self.history: list[tuple[str, str]] = []
        self.messages: list[dict[str, Any]] = []
        self.turn_interrupted = False
        self.stream_final_at = None
        self.stream_first_text_at = None
        self.stream_first_fact_at = None
        self._worker = None
        self._worker_route = None
        self._worker_files = []
        self._worker_context = None
        self._worker_lock = threading.RLock()
        self._worker_closed = False
        self._last_snapshot = None
        self.access = None  # CallAccess of the owner's call: the code, confirmations, running commands

    def _provider_route(self):
        if not self.config.fast_agent_provider_chain_enabled:
            return super()._provider_route()
        key = os.environ.get("ZAI_API_KEY", "")
        if not key:raise PermissionError("Native incident provider binding unavailable: ZAI_API_KEY")
        return ("generic.glm-5.3-flash", "https://api.z.ai/api/coding/paas/v4", key)

    def check_command(self, job) -> str:
        """The outcome of a running command in a sentence; empty while it still runs."""
        messages, history, turn = list(self.messages), list(self.history), self.access.read()['turn']
        answer = self.reply(
            f"(это не владелец, а телефон) Вызови command_result для {job['id']}. Если команда ещё выполняется, ответь "
            f"одним словом ЖДУ. Если закончилась, скажи итог по его просьбе: «{job['heard']}».", on_phrase=lambda _phrase: None)
        self.access.update(turn=turn)  # a check between his question and his «да» is not a turn of his
        if re.match(r'\W*жду\b', answer.casefold()):
            self.messages, self.history = messages, history
            return ''
        return answer

    def _write_context(self, text: str) -> Path:
        runtime_dir = Path("/run/agentcall/fast-agent")
        runtime_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
        os.chmod(runtime_dir, 0o700)
        path = runtime_dir / f"turn-{uuid.uuid4().hex}.json"
        payload = dict(self.agent_context)
        payload["turn_id"] = path.stem.removeprefix("turn-")
        if text:
            self._voice_turn_id = payload['turn_id']
            if self.access is not None:
                self.access.next_turn()
        payload["current_utterance"] = " ".join(text.split())[:512]
        payload["previous_assistant"] = next(
            (
                content
                for role, content in reversed(self.history)
                if role == "ассистент"
            ),
            "",
        )[:512]
        descriptor = os.open(
            path,
            os.O_WRONLY | os.O_CREAT | os.O_EXCL,
            0o600,
        )
        with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
            json.dump(payload, handle, ensure_ascii=False)
        return path

    def reply_stream(self, text: str, on_phrase) -> str:
        return self.reply(text, on_phrase=on_phrase)

    def reply(self, text: str, *, on_phrase=None) -> str:
        if self.config.fast_agent_provider_chain_enabled and on_phrase is None:
            on_phrase=lambda _phrase:None
        if not self.available:
            raise RuntimeError("Fast Agent exact-session runtime is unavailable")
        from noticeplace_voice_context import explicit_incident_acknowledgement, ScopedNoticePlaceVoiceStore, RecipientNoticePlaceVoiceStore
        if ((self.agent_context.get('call_mode') == 'qa_scoped' or self.agent_context.get('voice_recipient_proof'))
                and explicit_incident_acknowledgement(text)):
            # The scoped adapter already fences id/project/correlation/TTL and
            # persists an attempted-action receipt before POST. Never ask a
            # model to reinterpret an unambiguous current receipt statement.
            try:
                if self.agent_context.get('voice_recipient_proof'):
                    receipt = RecipientNoticePlaceVoiceStore(self.agent_context).acknowledge(utterance=text)
                else:
                    receipt = ScopedNoticePlaceVoiceStore(self.agent_context).acknowledge(self.agent_context['incident_id'])
            except PermissionError:
                receipt = {'state':'unbound'}
            answer = ('Отметил уведомление как полученное.'
                      if receipt.get('ok') is True and receipt.get('state') in ('acknowledged','resolved')
                      else 'Не удалось однозначно определить доставленное вам уведомление. Уточните, какое уведомление вы подтверждаете.'
                      if receipt.get('state') == 'unbound'
                      else 'Результат отметки пока неизвестен. Повторять действие не буду.')
            self.history.extend((('пользователь',text[:512]),('ассистент',answer)))
            if self.messages:
                self.messages.extend({'role':role,'content':[{'type':'text','text':content}]}
                                     for role,content in (('user',text[:512]),('assistant',answer)))
            self.turn_interrupted = False
            if on_phrase is not None:
                on_phrase(answer)
            return answer
        routing_started = time.monotonic()
        model, base_url, api_key = self._provider_route()
        _log(f"fast-agent provider_admission elapsed={time.monotonic()-routing_started:.3f}s")
        def redact(value: str) -> str:
            for secret in (api_key, self.config.llm_api_key):
                if secret:
                    value = value.replace(secret, '[redacted]')
            return value
        context_path = self._write_context(text)
        incoming_snapshot = self._incoming_snapshot(text)
        status_prompt = self._status_prompt(text,incoming_snapshot) if on_phrase is not None and self.runner is subprocess.run else None
        heard_fact=self._status_fact(incoming_snapshot) if status_prompt else ''
        if heard_fact:
            status_prompt+='\nВ звонке уже сказано: '+heard_fact+' Не повторяй этот факт; продолжи только проверенными темами карточек.'
        prompt_path = context_path.with_suffix(".prompt.json")
        result_path = context_path.with_suffix(".history.json")
        turn_config_path = context_path.with_suffix('.config.yaml')
        card_path = context_path.with_suffix('.card.yaml')
        stream_path = context_path.with_suffix('.stream.jsonl')
        messages = list(self.messages)
        if not messages:
            # The audible opening is the assistant's first message too.
            messages.extend({"role": "assistant" if role == "ассистент" else "user",
                             "content": [{"type": "text", "text": content}]}
                            for role, content in self.history)
        messages.append({"role": "user", "content": [{"type": "text", "text":
            status_prompt or self._prompt(text, context_path.stem.removeprefix('turn-'),
                                         incoming_snapshot=incoming_snapshot)}]})
        if self.turn_interrupted:
            messages[-1]['content'][0]['text'] += (
                '\nПредыдущий ход был прерван: не повторяй прежние действия или отправки. '
                'Сначала проверь статус по сохранённым квитанциям; неизвестный результат '
                'не означает, что действие не выполнено. Не исполняй повторно старую просьбу.'
            )
        with prompt_path.open("x", encoding="utf-8") as handle:
            os.chmod(prompt_path, 0o600)
            json.dump({"messages": messages}, handle, ensure_ascii=False)
        stdio = " ".join(
            shlex.quote(part)
            for part in (
                self.config.fast_agent_python,
                self.config.fast_agent_mcp_script,
                "--context",
                str(context_path),
            )
        )
        command = [
            self.config.fast_agent_bin,
            "go",
            "--home",
            self.config.fast_agent_home,
            "--stdio",
            stdio,
            "--prompt-file",
            str(prompt_path),
            "--results",
            str(result_path),
            "--model",
            model.split("?", 1)[0]
            + "?reasoning=" + self.config.llm_reasoning_effort,
            "--base-url",
            base_url,
            "--url",
            self.config.fast_agent_herder_url,
            "--no-shell",
            "--no-subagents",
            "--quiet",
            "--timeout",
            str(self.config.fast_agent_timeout),
        ]
        scoped = self.agent_context.get('call_mode') in ('qa_scoped','recipient_bound')
        if scoped:
            # The QA profile has no direct or configured global MCP connections.
            position = command.index('--url')
            del command[position:position+2]
        mcp_config = Path(self.config.fast_agent_home) / "fastagent.config.yaml"
        has_mcp_config = mcp_config.is_file()
        if self.config.fast_agent_fallback_enabled or on_phrase is not None or scoped:
            # Config takes precedence over FAST_AGENT_RETRIES in this SDK,
            # including the default llm_retries=2. Preserve the existing MCP
            # configuration and override only the retry count for this turn.
            config_text = mcp_config.read_text(encoding='utf-8') if has_mcp_config else ''
            if scoped:
                import yaml
                document = yaml.safe_load(config_text) or {}
                document['mcp'] = {'servers':{}}
                config_text = yaml.safe_dump(document)
            config_text = re.sub(r'(?m)^llm_retries:[^\n]*(?:\n|$)', '', config_text)
            with turn_config_path.open('x', encoding='utf-8') as handle:
                os.chmod(turn_config_path, 0o600)
                handle.write(config_text + '\nllm_retries: 0\n')
            command.extend(('--config-path', str(turn_config_path)))
        elif has_mcp_config:
            command.extend(("--config-path", str(mcp_config)))
        if has_mcp_config and not scoped:
            command.extend(("--servers", "NoticePlace"))
        environment = {
            "PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"),
            "HOME": "/root",
            "LANG": os.environ.get("LANG", "C.UTF-8"),
            "GENERIC_API_KEY": api_key,
        }
        if self.agent_context.get('call_mode') == 'qa_scoped':
            from noticeplace_voice_context import qa_scope_environment
            environment.update(qa_scope_environment())
        if self.agent_context.get('voice_recipient_proof'):
            environment.update({k:os.environ[k] for k in ('NOTICEPLACE_API_URL',) if k in os.environ})
        if on_phrase is not None:
            hooks = Path(__file__).resolve().parents[1] / 'agentcall_fast_agent_voice_hooks.py'
            from agentcall_fast_agent_worker import compose_voice_instruction
            with card_path.open('x') as handle:
                os.chmod(card_path, 0o600)
                json.dump({'name':'voice', 'default':True, 'type':'agent',
                    'instruction':compose_voice_instruction(VOICE_INSTRUCTION),
                    'tool_hooks':{name:str(hooks)+':'+name for name in ('before_llm_call','after_llm_call')}}, handle)
            command.extend(('--agent-cards', str(card_path), '--agent', 'voice'))
            stream_path.touch(mode=0o600, exist_ok=False)
            environment['AGENTCALL_STREAM_PATH'] = str(stream_path)
        started = time.monotonic()
        self.turn_interrupted = True
        emitted = 0
        self.stream_final_at = None
        self.stream_first_text_at = None
        self.stream_first_fact_at = None
        try:
            if heard_fact:
                # This is an actual owner-scoped read, before any SDK request.
                # Keep the spoken fact even if a later native turn fails.
                self.messages=messages+[{'role':'assistant','content':[{'type':'text','text':heard_fact}]}]
                self.stream_first_fact_at=time.monotonic()
                on_phrase(heard_fact)
                _log('fast-agent first_factual_status source=fresh_noticeplace')
            if on_phrase is not None and self.runner is subprocess.run:
                from agentcall_fast_agent_worker import TurnProcess
                try:worker=self._ensure_worker((model,base_url,api_key))
                except Exception as error:  # nothing was asked of it yet, so a second start repeats no action
                    _log(f'fast-agent worker start failed={type(error).__name__}: {redact(str(error))[:240]}')
                    worker=self._ensure_worker((model,base_url,api_key),own_server_only=True)
                # Only one serial turn uses this call-owned context. The MCP
                # refresh validates immutable caller/session binding per tool.
                self._worker_context.write_text(context_path.read_text())
                result_path.touch(mode=0o600,exist_ok=False)
                turn=TurnProcess(worker,{'prompt':str(prompt_path),'result':str(result_path),
                    'stream':str(stream_path),'turn':context_path.stem.removeprefix('turn-'),
                    'agent':'voice_status' if status_prompt else 'voice','timeout':self.config.fast_agent_timeout,
                    'heard_fact':heard_fact})
                result, emitted = self._run_stream_cli(command, env=environment,
                    cwd=self.config.fast_agent_home, timeout=self.config.fast_agent_timeout + 5,
                    stream_path=stream_path, on_phrase=lambda p: on_phrase(redact(p)),process=turn)
                self.model_route=turn.model_route
                _log('incident_model_route call='+self.agent_context.get('secretary_voice_call_id','')+
                     ' turn='+turn.request['turn']+' route='+json.dumps(turn.model_route,separators=(',',':')))
            else:
                result = self.runner(command, capture_output=True, text=True,
                    timeout=self.config.fast_agent_timeout + 5, env=environment,
                    cwd=self.config.fast_agent_home)
        except Exception as error:
            # Never re-enter a tool turn after timeout/unknown completion.
            _log(f'fast-agent turn failed={type(error).__name__}: {redact(str(error))[:240]}')
            raise RuntimeError('Fast Agent turn interrupted; no action replay attempted') from None
        finally:
            # Keep tool receipts in this call, even when rendering the answer
            # fails. Never infer the selected target from another call's latest
            # global Fast Agent session, or resend an accepted action here.
            if result_path.exists():
                try:
                    exported = json.loads(result_path.read_text(encoding="utf-8"))
                    saved = exported.get("messages")
                    if isinstance(saved, list) and all(isinstance(m, dict) for m in saved):
                        self.messages = saved
                except (OSError, ValueError, AttributeError):
                    _log("fast-agent could not read this call's exported history")
            prompt_path.unlink(missing_ok=True)
            result_path.unlink(missing_ok=True)
            turn_config_path.unlink(missing_ok=True)
            card_path.unlink(missing_ok=True)
            stream_path.unlink(missing_ok=True)
            audit = context_path.with_suffix(".audit.jsonl")
            if audit.exists():
                for line in audit.read_text().splitlines()[-8:]:
                    _log("session tool " + redact(line)[:500])
                audit.unlink(missing_ok=True)
            context_path.unlink(missing_ok=True)
        _log(f"fast-agent elapsed={time.monotonic() - started:.3f}s effort={self.config.llm_reasoning_effort}")
        if result.returncode != 0:
            if (model == self.config.fast_agent_model and base_url == self.config.fast_agent_base_url
                    and self.config.fast_agent_fallback_enabled
                    and re.search(r'(?:Error code:|HTTP(?: status)?[ :=]+|status_code[ :=]+)\s*'
                                  r'(?:429|500|502|503|504|529)\b',
                                  result.stderr + '\n' + result.stdout, re.IGNORECASE)):
                # A known rejection after tools affects only future turns.
                # Exported history stays intact and this turn is never restarted.
                self._mark_primary_unavailable()
            detail = redact(" ".join(result.stderr.split()))[:240]
            raise RuntimeError(f"Fast Agent failed ({result.returncode}): {detail}")
        model_tail=clean_fast_agent_answer(result.stdout) if result.stdout.strip() or not heard_fact else ''
        answer = ' '.join(part for part in (heard_fact,model_tail) if part)
        tool_trace = redact(" ".join(
            line.strip()
            for line in result.stderr.splitlines()
            if "[agentcall-session-mcp]" in line
        ))[:500]
        if tool_trace:
            _log(tool_trace)
        self.history.extend((("пользователь", text[:512]), ("ассистент", answer)))
        self.turn_interrupted = False
        if on_phrase is not None and not emitted:
            spoken_tail=text_for_speech(model_tail)
            if spoken_tail:on_phrase(spoken_tail)
        return answer
