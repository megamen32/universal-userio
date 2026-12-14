"""Exercise the existing STT clients against one independent HTTP provider."""
import importlib
import json
import subprocess
import sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread


def test_common_http_provider_without_mesh(tmp_path, monkeypatch):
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
    monkeypatch.setenv('USERIO_STT_URL', f'http://127.0.0.1:{server.server_port}/v1/audio/transcriptions')
    monkeypatch.setenv('USERIO_STT_API_KEY', 'fixture-key')
    for key in ('AGENTCALL_STT_URL', 'AGENTCALL_STT_API_KEY', 'USERIO_MESH_CORE_SOCKET'):
        monkeypatch.delenv(key, raising=False)
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'src/universal_userio/voice'))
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
        assert all(path == '/v1/audio/transcriptions' and auth == 'Bearer fixture-key' for path, auth, _ in calls)
    finally:
        server.shutdown()
        server.server_close()
        thread.join()


def test_voice_specific_provider_does_not_inherit_other_provider_key(monkeypatch):
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'src/universal_userio/voice'))
    bridge = importlib.import_module('agentcall_realtime_bridge')
    monkeypatch.setenv('AGENTCALL_STT_URL', 'http://127.0.0.1:12345/transcribe')
    monkeypatch.delenv('AGENTCALL_STT_API_KEY', raising=False)
    monkeypatch.setenv('USERIO_STT_URL', 'http://127.0.0.1:54321/transcribe')
    monkeypatch.setenv('USERIO_STT_API_KEY', 'not-for-voice-override')
    config = bridge.BackendConfig.from_environment()
    assert config.stt_url == 'http://127.0.0.1:12345/transcribe'
    assert config.stt_api_key == ''
