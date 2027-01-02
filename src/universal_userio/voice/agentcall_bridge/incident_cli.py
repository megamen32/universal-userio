"""Streaming CLI process adapter for incident turns."""

from __future__ import annotations

from pathlib import Path

import hashlib
import json
import os
import subprocess
import threading
import time

from .events import _log
from .provider import OWNER_MODES, SNAPSHOT_READERS, VOICE_INSTRUCTION, worker_environment, worker_python
from .speech_phrases import SpeechPhrases


class IncidentCLI:
    def _run_stream_cli(self, command, *, env, cwd, timeout, stream_path, on_phrase, process=None):
        """Keep the supported CLI/results path, observe its public card hooks."""
        cli_started = time.monotonic()
        persistent = process is not None
        if process is None:
            process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                       text=True, env=env, cwd=cwd)
        output, failures = [], []
        def finish():
            try:
                output.append(process.communicate(timeout=timeout))
            except Exception as error:
                failures.append(error)
                process.kill()
                if not persistent:process.communicate()
        waiter = threading.Thread(target=finish)
        waiter.start()
        phrases = SpeechPhrases()
        emitted, pending = 0, ''
        round_first_text_at = None
        round_started = None
        llm_round = 0
        position = 0
        try:
            while waiter.is_alive() or stream_path.stat().st_size > position:
                with stream_path.open() as handle:
                    handle.seek(position)
                    pending += handle.read()
                    position = handle.tell()
                if position > 524288 or len(pending) > 65536:
                    raise RuntimeError('FastAgent speech stream saturated')
                while '\n' in pending:
                    line, pending = pending.split('\n', 1)
                    event = json.loads(line)
                    kind = event.get('event')
                    if kind == 'start':
                        llm_round += 1
                        round_started = event.get('at', time.monotonic())
                        _log(f"fast-agent llm_start round={llm_round} "
                             f"cli_elapsed={max(0, round_started-cli_started):.3f}s")
                    if kind == 'end' and round_started is not None:
                        _log(f"fast-agent llm_end round={llm_round} "
                             f"elapsed={max(0, event.get('at', time.monotonic())-round_started):.3f}s "
                             f"final={bool(event.get('final'))}")
                    if kind == 'end' and event.get('final'):
                        self.stream_final_at = event.get('at')
                    if kind in {'start', 'tool', 'rollback'}:
                        phrases.reset()
                        round_first_text_at = None
                    if kind == 'text' and event.get('text') and round_first_text_at is None:
                        round_first_text_at = event.get('at', time.monotonic())
                        _log(f'fast-agent first_content_delta round={llm_round} '
                             f'llm_elapsed={max(0,round_first_text_at-(round_started or cli_started)):.3f}s '
                             f'cli_elapsed={max(0,round_first_text_at-cli_started):.3f}s')
                    if kind == 'rollback' and emitted:
                        raise RuntimeError('partial voice stream rolled back; no turn replay')
                    for phrase in phrases.push(event.get('text', '') if kind == 'text' else '',
                                               final=kind == 'end' and event.get('final')):
                        if self.stream_first_text_at is None:
                            self.stream_first_text_at = round_first_text_at
                            _log(f"fast-agent first_safe_phrase round={llm_round} "
                                 f"cli_elapsed={time.monotonic()-cli_started:.3f}s")
                        on_phrase(phrase)
                        emitted += 1
                if waiter.is_alive():
                    time.sleep(0.025)
            if failures:
                raise failures[0]
            stdout, stderr = output[0]
            return subprocess.CompletedProcess(command, process.returncode, stdout, stderr), emitted
        finally:
            if persistent:
                # A speech callback failure must settle the admitted SDK turn,
                # not kill it and race the next caller turn.
                waiter.join(timeout=timeout + 1)
            if process.poll() is None:
                process.kill()
            waiter.join(timeout=timeout + 1)

    def _ensure_worker(self, route, *, own_server_only=False):
        from agentcall_fast_agent_worker import VoiceWorker
        model, base_url, api_key = route
        signature = (model, base_url, hashlib.sha256(api_key.encode()).hexdigest(),self.config.llm_reasoning_effort)
        with self._worker_lock:
            if self._worker_closed:raise RuntimeError('phone brain already closed')
            if self._worker is not None and self._worker.alive and self._worker_route == signature:
                return self._worker
            self._dispose_worker()
            context = self._write_context('')
            config = context.with_suffix('.worker.yaml')
            card = context.with_suffix('.worker-card.yaml')
            status = card.with_name(card.stem+'-status.yaml')
            self._worker_files = [context,config,card,status]
            self._worker_context = context
            mcp_config = Path(self.config.fast_agent_home)/'fastagent.config.yaml'
            for path,content in ((config,mcp_config.read_text() if mcp_config.is_file() else ''),
                (card,json.dumps({'name':'voice','default':True,'type':'agent','instruction':VOICE_INSTRUCTION,
                    'tool_hooks':{name:str(Path(__file__).resolve().parents[1] / 'agentcall_fast_agent_voice_hooks.py')+':'+name
                                  for name in ('before_llm_call','after_llm_call','before_tool_call','after_tool_call')}}))):
                fd=os.open(path,os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600)
                with os.fdopen(fd,'w') as handle:handle.write(content)
            python=worker_python(self.config)
            environment=worker_environment(api_key)
            if self.config.fast_agent_provider_chain_enabled:
                environment.update({k:os.environ[k] for k in ("ZAI_API_KEY","CODEX_API_KEY","AGENTCALL_QA_SCOPE") if k in os.environ})
                environment["MINIMAX_API_KEY"]=self.config.llm_api_key
            if self.agent_context.get('voice_recipient_proof'):
                environment.update({k:os.environ[k] for k in ('NOTICEPLACE_API_URL',) if k in os.environ})
            if self.agent_context.get('call_mode') == 'qa_scoped':
                from noticeplace_voice_context import qa_scope_environment, qa_incident_scope
                qa_incident_scope(self.agent_context)
                environment.update(qa_scope_environment())
            started=time.monotonic()
            try:
                self._worker=VoiceWorker(python,{'config':str(config),'card':str(card),'home':self.config.fast_agent_home,
                    'model':model.split('?',1)[0]+'?reasoning='+self.config.llm_reasoning_effort,
                    'base_url':base_url,'herder_url':self.config.fast_agent_herder_url,
                    'mcp_python':self.config.fast_agent_python,'mcp_script':self.config.fast_agent_mcp_script,
                    'context':str(context),'python_path':environment.get('PYTHONPATH',''),
                    'access':str(self.access.path) if self.access is not None else '',
                    'own_server_only':own_server_only,
                    'provider_chain':self.config.fast_agent_provider_chain_enabled},
                    env=environment,cwd=self.config.fast_agent_home,timeout=30)
                self._worker_route=signature
                _log(f'fast-agent worker_ready elapsed={time.monotonic()-started:.3f}s')
                return self._worker
            except BaseException:
                self._dispose_worker()
                raise

    def prewarm(self):
        if self.runner is not subprocess.run or not self.available:return
        if self.agent_context.get('call_mode') in OWNER_MODES:
            SNAPSHOT_READERS.submit(self._read_owner_snapshot, '')
        try:self._ensure_worker(self._provider_route())
        except Exception as error:_log(f'fast-agent prewarm unavailable={type(error).__name__}: {str(error)[:240]}')

    def _dispose_worker(self):
        if self._worker is not None:
            self._worker.close();self._worker=None
        for path in self._worker_files:path.unlink(missing_ok=True)
        self._worker_files=[];self._worker_context=None;self._worker_route=None

    def close(self):
        self._worker_closed=True
        with self._worker_lock:self._dispose_worker()
