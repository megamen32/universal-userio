"""Run the actual MatrixRTC worker with a test-only PCM engine seam.

No STT/TTS service, LLM, PSTN or host runtime is invoked. The real worker,
AudioSocket PCM pump and playback, RTC and durable caller are not replaced.
"""
from __future__ import annotations

import asyncio
from dataclasses import dataclass
from itertools import repeat
import json
import os
from pathlib import Path
import sys
import uuid
import wave

from fixture import AUTH, RATE, probe, recognize, require_binding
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
        self.prepared[voice_id] = Entry()
        await self.originate(voice_id)


class ArchiveTap:
    """Keep the original RTC rate for the independently exported evidence."""

    sample_rate = RATE

    def __init__(self, output):
        self.output = output
        self.bytes_written = 0

    def incoming(self, pcm):
        self.bytes_written += len(pcm)
        if self.bytes_written > RATE * 2 * 45:
            raise RuntimeError('qa_capture_budget_exceeded')
        self.output.writeframes(pcm)

    def fail(self, reason):
        raise RuntimeError(reason)


def engine(root, voice):
    async def handle(reader, writer, broker, config, prepared, *, hangup, answer_gate):
        kind, raw = await voice.read_audiosocket_frame(reader)
        if kind != voice.UUID_KIND or not await answer_gate(str(uuid.UUID(bytes=raw)), None):
            raise RuntimeError('missing_answer')
        voice_id = str(uuid.UUID(bytes=raw))
        prepared.pop(voice_id)
        folder = root / 'archive' / voice_id
        folder.mkdir(parents=True, mode=0o700)
        queue = asyncio.Queue(maxsize=32)
        hung_up = asyncio.Event()
        outbound = voice.SpeechPCM(probe('a'), RATE, applied_speed=1)
        publisher = asyncio.create_task(voice.send_pcm_stream(writer, repeat(outbound), hung_up, speed=1))
        captured = bytearray()
        received = False
        with wave.open(str(folder / 'caller.wav'), 'wb') as out:
            out.setparams((1, 2, RATE, 0, 'NONE', ''))
            archive = ArchiveTap(out)
            pump = asyncio.create_task(voice.pump_audio(reader, queue, hung_up, recorder=archive))
            try:
                first = True
                async with asyncio.timeout(45):
                    while (pcm := await queue.get()) is not None:
                        if publisher.done():
                            await publisher
                        if first:
                            first = False
                            await broker.emit({'event': 'active', 'callId': voice_id})
                        if not received:
                            captured.extend(pcm)
                            if len(captured) >= 8000 * 2:
                                # Verify the same signal after the real VAD/STT
                                # input path has normalized it to 8 kHz.
                                check, _ = voice.resample_pcm16(bytes(captured), 8000, RATE, None)
                                received = recognize(check, 'b')
                                if received:
                                    (root / 'worker-proof.json').write_text(json.dumps({
                                        'voice_call_id': voice_id, 'received_pcm_bytes': archive.bytes_written,
                                        'recognized_probe': 'b', 'test_only': True}))
                    await pump  # Capture failure is not a successful receive.
                if not received:
                    raise RuntimeError('recipient_probe_not_recognized')
            finally:
                for task in (publisher, pump):
                    if not task.done():
                        task.cancel()
                await asyncio.gather(publisher, pump, return_exceptions=True)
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
