"""Select a single OpenAI-compatible transcription route before dispatch."""
from dataclasses import dataclass, field
import json
from urllib.parse import urlsplit


@dataclass(frozen=True)
class Provider:
    backend: str
    url: str
    model: str
    key: str = field(repr=False)
    streaming: bool = False
    legacy_socket: str = ''


def select(env, *, voice=False):
    override = voice and 'AGENTCALL_STT_URL' in env
    backend = 'http' if override else env.get('USERIO_STT_BACKEND', 'http')
    if backend not in ('local', 'http', 'mesh-core'):
        raise ValueError('invalid USERIO_STT_BACKEND')
    url = (env['AGENTCALL_STT_URL'] if override else
           env.get('USERIO_STT_URL') or env.get('USERIO_WHISPER_URL') or '')
    if not url and 'USERIO_STT_BACKEND' not in env and not override:
        url = 'http://192.168.2.75:7653/v1/audio/transcriptions'
    parsed = urlsplit(url)
    if parsed.scheme not in ('http', 'https') or not parsed.hostname or parsed.username is not None:
        raise ValueError('explicit STT HTTP endpoint required')
    if backend != 'http' and parsed.hostname not in ('127.0.0.1', '::1', 'localhost'):
        raise ValueError('local and mesh-core STT require a loopback endpoint')
    key = '' if override else (env.get('USERIO_STT_API_KEY') or env.get('USERIO_WHISPER_API_KEY')
                                or (env.get('GREPMESH_STT_API_KEY') if 'USERIO_STT_BACKEND' not in env else '') or '')
    model = 'whisper-1' if override else (env.get('USERIO_STT_MODEL') or env.get('USERIO_WHISPER_MODEL') or 'whisper-1')
    if voice:
        key = env.get('AGENTCALL_STT_API_KEY', key)
        model = env.get('AGENTCALL_STT_MODEL') or model
    legacy = (env.get('USERIO_MESH_CORE_SOCKET', '') if voice and not override
              and 'USERIO_STT_BACKEND' not in env and model == 'whisper-1' else '')
    return Provider(backend, url, model, key.strip(), not override and env.get('USERIO_STT_STREAM') == '1', legacy)


def transcript_events(lines):
    for line in lines:
        if not line.startswith(b'data:'):
            continue
        event = json.loads(line[5:])
        kind = event.get('type')
        if kind == 'transcript.text.delta' and isinstance(event.get('delta'), str):
            yield event
        elif kind == 'transcript.text.done' and isinstance(event.get('text'), str):
            yield event
            return
        else:
            raise ValueError('invalid transcription stream event')
    raise ValueError('incomplete transcription stream')
