"""Run the actual MatrixRTC worker with a test-only PCM engine seam.

No speech, LLM, AgentCall network, PSTN or host runtime is invoked. The real
worker, AudioSocket framing, RTC and durable caller are not replaced.
"""
from __future__ import annotations

import asyncio
from dataclasses import dataclass
import json
import os
from pathlib import Path
import sys
import uuid
import wave

from fixture import AUTH, FRAME, RATE, probe, recognize, require_binding
from qa_diagnostic import allowed, failure_code, SAFE_CALL_REASONS, WORKER_PHASES


@dataclass
class Config:
    tts_provider: str = 'qa-pcm'
    request_timeout: int = 5


@dataclass
class Entry:
    account_ref: str = 'fixture'
    peer_ref: str = 'fixture'
    peer_label: str = 'fixture'


class Controller:
    def __init__(self, config, prepared, *, originate):
        self.prepared, self.originate = prepared, originate

    async def prepare(self, *args, **kwargs):
        voice_id = str(uuid.uuid4())
        from universal_userio.voice import agentcall_realtime_bridge as voice
        self.prepared[voice_id] = voice.PreparedCall(
            greeting_text="", greeting_pcm=b"", attention_text="", attention_pcm=b"",
            context="", agent_context={}, created_at=0.0
        )
        await self.originate(voice_id)


async def publish(writer, voice):
    pcm = probe('a')
    while True:
        for offset in range(0, len(pcm), FRAME * 2):
            writer.write(voice.pack_audiosocket_frame(0x16, pcm[offset:offset + FRAME * 2]))
            await writer.drain()
            await asyncio.sleep(.02)


def engine(root, voice):
    async def handle(reader, writer, broker, config, prepared, *, hangup, answer_gate):
        kind, raw = await voice.read_audiosocket_frame(reader)
        if kind != voice.UUID_KIND or not await answer_gate(str(uuid.UUID(bytes=raw)), None):
            raise RuntimeError('missing_answer')
        voice_id = str(uuid.UUID(bytes=raw))
        prepared.pop(voice_id)
        folder = root / 'archive' / voice_id
        folder.mkdir(parents=True, mode=0o700)
        captured = bytearray()
        count, received = 0, False
        task = asyncio.create_task(publish(writer, voice))
        try:
            with wave.open(str(folder / 'caller.wav'), 'wb') as out:
                out.setparams((1, 2, RATE, 0, 'NONE', ''))
                while True:
                    try:
                        kind, pcm = await asyncio.wait_for(voice.read_audiosocket_frame(reader), 15)
                    except asyncio.IncompleteReadError:
                        break
                    if task.done():
                        await task  # A failed publisher is never a successful media check.
                    if kind != 0x16:
                        continue
                    count += len(pcm)
                    if count > RATE * 2 * 45:
                        raise RuntimeError('qa_capture_budget_exceeded')
                    out.writeframes(pcm)
                    if count == len(pcm):
                        await broker.emit({'event': 'active', 'callId': voice_id})
                    if not received:
                        captured.extend(pcm)
                        if len(captured) >= RATE * 2 and recognize(bytes(captured), 'b'):
                            received = True
                            (root / 'worker-proof.json').write_text(json.dumps({
                                'voice_call_id': voice_id, 'received_pcm_bytes': count,
                                'recognized_probe': 'b', 'test_only': True}))
            if not received:
                raise RuntimeError('recipient_probe_not_recognized')
        finally:
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)
        await broker.emit({'event': 'ended', 'callId': voice_id})
    return handle


def main(stage):
    request = json.loads(sys.stdin.readline(65537))
    require_binding(request, os.environ.get('QA_ROOM'), os.environ.get('QA_NAMESPACE'))
    if os.environ.get('USERIO_MATRIX_RTC_AUTH_URL') != AUTH or request.get('rtc_auth_url') != AUTH:
        raise PermissionError('isolated_rtc_url_required')
    root = Path(os.environ['QA_ROOT'])
    from universal_userio.voice import agentcall_realtime_bridge as voice
    from universal_userio import matrix_call_worker, call_audio
    call_audio.ARCHIVE = root / 'archive'
    # Keep real framing helpers but replace every conversational effect.
    voice.BackendConfig.from_environment = classmethod(lambda cls: Config())
    voice.CallController = Controller
    voice.handle_call = engine(root, voice)
    sys.modules['agentcall_realtime_bridge'] = voice
    asyncio.run(matrix_call_worker.run(request, stage))


if __name__ == '__main__':
    stage = {'name': 'request_decode'}
    try:
        main(stage)
    except Exception as error:
        # Never print a provider response, credential, request or traceback.
        print(json.dumps({'event': 'error',
                          'reason': allowed(type(error).__name__, SAFE_CALL_REASONS) or 'fixture_process_failed',
                          'phase': allowed(stage['name'], WORKER_PHASES),
                          'qa_failure_code': failure_code(error)}), flush=True)
        raise SystemExit(1) from None
