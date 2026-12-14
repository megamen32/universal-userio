"""Exercise the existing STT clients against one independent HTTP provider."""
import importlib
import os
import json
import subprocess
import sys
import pytest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread


@pytest.mark.parametrize('backend', ['http', 'local', 'mesh-core'])
def test_common_http_provider_without_mesh(tmp_path, monkeypatch, backend):
    calls = []

    class Provider(BaseHTTPRequestHandler):
        def do_POST(self):
            calls.append((self.path, self.headers.get('Authorization'),
                          self.rfile.read(int(self.headers['Content-Length']))))
            body = json.dumps({'text': 'fixture speech', 'segments': []}).encode()
            self.send_response(200)
            self.send_header('Content-Type', 'application/json')
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(('127.0.0.1', 0), Provider)
    thread = Thread(target=server.serve_forever)
    thread.start()
    monkeypatch.setenv('USERIO_STT_BACKEND', backend)
    monkeypatch.setenv('USERIO_STT_MODEL', 'gigaam-v3')
    monkeypatch.setenv('USERIO_STT_URL', f'http://127.0.0.1:{server.server_port}/v1/audio/transcriptions')
    monkeypatch.setenv('USERIO_STT_API_KEY', 'fixture-key')
    for key in ('AGENTCALL_STT_URL', 'AGENTCALL_STT_API_KEY', 'USERIO_MESH_CORE_SOCKET'):
        monkeypatch.delenv(key, raising=False)
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[1] / 'src/universal_userio/voice'))
    try:
        bridge = importlib.import_module('agentcall_realtime_bridge')
        recording = importlib.import_module('agentcall_recording_transcribe')
        from universal_userio.messenger_max_media import transcribe

        assert transcribe(b'fixture', 'audio/wav')['transcript'] == 'fixture speech'
        pcm = b'\x01\x00\x32\x00' * 100
        assert recording.post_stt(pcm, 8000)['text'] == 'fixture speech'
        assert bridge.LocalSpeechPipeline(bridge.BackendConfig.from_environment()).transcribe(pcm) == 'fixture speech'
        script = """import { transcribeTelegramAudio } from './deploy/telegram-qr-connector/transcription.mjs';
const client = { downloadMedia: async () => Buffer.from('fixture') };
const message = { id: 1, media: { document: { mimeType: 'audio/wav', attributes: [] } } };
const r = await transcribeTelegramAudio(client, message, { apiKey: process.env.USERIO_STT_API_KEY });
if (r.transcript !== 'fixture speech') process.exit(1);"""
        subprocess.run(['node', '--input-type=module', '-e', script], check=True,
                       cwd=Path(__file__).resolve().parents[1], timeout=10)
        assert len(calls) == 4
        assert all(b'gigaam-v3' in body for _, _, body in calls)
        assert all(path == '/v1/audio/transcriptions' and auth == 'Bearer fixture-key' for path, auth, _ in calls)
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


def test_voice_specific_provider_does_not_inherit_other_provider_key(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[1] / 'src/universal_userio/voice'))
    bridge = importlib.import_module('agentcall_realtime_bridge')
    monkeypatch.setenv('AGENTCALL_STT_URL', 'http://127.0.0.1:12345/transcribe')
    monkeypatch.delenv('AGENTCALL_STT_API_KEY', raising=False)
    monkeypatch.setenv('USERIO_STT_URL', 'http://127.0.0.1:54321/transcribe')
    monkeypatch.setenv('USERIO_STT_API_KEY', 'not-for-voice-override')
    config = bridge.BackendConfig.from_environment()
    assert config.stt_url == 'http://127.0.0.1:12345/transcribe'
    assert config.stt_api_key == ''


def test_stream_requires_terminal_event():
    from universal_userio.voice.stt_provider import transcript_events
    stream = transcript_events([b'data: {"type":"transcript.text.delta",\n', b'data: "delta":"partial"}\n', b'\n'])
    assert next(stream)['delta'] == 'partial'
    with pytest.raises(ValueError, match='incomplete'):
        next(stream)


@pytest.mark.parametrize('backend', ['local', 'mesh-core'])
def test_private_backends_reject_remote_endpoint(backend):
    from universal_userio.voice.stt_provider import select
    env = {'USERIO_STT_BACKEND': backend, 'USERIO_STT_URL': 'https://example.org/stt'}
    with pytest.raises(ValueError, match='loopback'):
        select(env)
    script = """import {selectStt} from './deploy/telegram-qr-connector/transcription.mjs';
import assert from 'node:assert/strict'; assert.throws(() => selectStt({}, JSON.parse(process.argv[1])));"""
    subprocess.run(['node', '--input-type=module', '-e', script, json.dumps(env)], check=True,
                   cwd=Path(__file__).resolve().parents[1], timeout=10)


@pytest.mark.skipif(not os.getenv('USERIO_QA_GIGAAM_WAV'), reason='requires isolated GigaAM QA provider')
@pytest.mark.parametrize('client', ['max', 'telegram', 'recording', 'voice', 'stream'])
def test_real_gigaam(client, monkeypatch):
    import wave
    root = Path(__file__).resolve().parents[1]
    monkeypatch.syspath_prepend(str(root / 'src/universal_userio/voice'))
    for key in ('AGENTCALL_STT_URL', 'AGENTCALL_STT_API_KEY', 'AGENTCALL_STT_MODEL'):
        monkeypatch.delenv(key, raising=False)
    monkeypatch.setenv('USERIO_STT_BACKEND', 'mesh-core')
    monkeypatch.setenv('USERIO_STT_URL', os.environ['USERIO_QA_GIGAAM_URL'])
    monkeypatch.setenv('USERIO_STT_MODEL', 'gigaam-v3')
    monkeypatch.setenv('USERIO_STT_API_KEY', 'synthetic-test')
    monkeypatch.setenv('USERIO_STT_STREAM', '1' if client == 'stream' else '0')
    path = Path(os.environ['USERIO_QA_GIGAAM_WAV'])
    with wave.open(str(path)) as wav:
        assert wav.getnchannels() == 1 and wav.getsampwidth() == 2
        pcm, rate = wav.readframes(wav.getnframes()), wav.getframerate()
    if client == 'max':
        from universal_userio.messenger_max_media import transcribe
        text = transcribe(path.read_bytes(), 'audio/wav', filename='fixture.wav')['transcript']
    elif client == 'telegram':
        script = """import {transcribeTelegramAudio, loadWhisperApiKey} from './deploy/telegram-qr-connector/transcription.mjs';
import {readFileSync} from 'node:fs';
const r = await transcribeTelegramAudio({downloadMedia: async () => readFileSync(process.env.USERIO_QA_GIGAAM_WAV)},
  {id: 42, media: {document: {mimeType:'audio/wav'}}}, {apiKey:loadWhisperApiKey(),timeoutMs:80000});
if (r.status !== 'completed') throw new Error(r.error); console.log(r.transcript);"""
        text = subprocess.check_output(['node', '--input-type=module', '-e', script], cwd=root, text=True, timeout=85)
    elif client == 'recording':
        text = importlib.import_module('agentcall_recording_transcribe').post_stt(pcm, rate)['text']
    else:
        bridge = importlib.import_module('agentcall_realtime_bridge')
        pipeline = bridge.LocalSpeechPipeline(bridge.BackendConfig.from_environment())
        # One turn after the fixture's 1.30–1.77 s pause. GigaAM drops the first
        # sentence on the full narrowband clip; keep that separate from transport QA.
        narrow = subprocess.check_output(['ffmpeg', '-v', 'error', '-i', str(path), '-ss', '1.5', '-ar', '8000',
                                          '-f', 's16le', 'pipe:1'], timeout=10)
        deltas = []
        text = pipeline.transcribe(narrow, on_delta=deltas.append if client == 'stream' else None)
        if client == 'stream':
            assert deltas and ''.join(deltas).strip() == text
        assert text.lower().strip(' .') == 'сегодня хорошая погода'
        return
    assert all(word in text.lower() for word in ('москва', 'столица', 'россии', 'погода')), text
