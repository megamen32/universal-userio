"""Voice gateway listener and process startup."""

from __future__ import annotations

from pathlib import Path
import argparse
import asyncio
import grp
import os
import signal
import threading

from .config import BackendConfig
from .controller import CallController
from .events import EventBroker, _log
from .pcm import wav_to_native_pcm
from .prepared import PreparedCall
from .prompts import CODE_WORDS, LOADING_WORDS, OWNER_GREETING, READY_SPEECH, WAITING_WORDS
from .provider import worker_environment, worker_python
from .sip import _cleanup_stale_call_channels
from .speech_pipeline import LocalSpeechPipeline
from .speech_text import text_for_speech
from .tempo import keep_tempo_warm, tempo_pcm


def set_incoming_socket_permissions(path: Path, configured_gid: int | None) -> None:
    if configured_gid is not None and (type(configured_gid) is not int or not 1<=configured_gid<=2147483647):
        raise ValueError('invalid incoming socket GID')
    gid=grp.getgrnam('asterisk').gr_gid if configured_gid is None else configured_gid
    os.chmod(path,0o660)
    os.chown(path,-1,gid)

async def prepare_fixed_speech(config: BackendConfig) -> None:
    """Speak the known phrases once, so that a call needs neither synthesis nor ffmpeg nor the disk for them."""
    controller = CallController(config, {})
    greeting_wav = Path(config.incoming_greeting_wav)
    from agentcall_dot import dots
    about_dots = [phrase for dot in dots() for phrase in dot.words.values()]
    for phrase in (OWNER_GREETING, *about_dots, *LOADING_WORDS, *WAITING_WORDS, *CODE_WORDS):
        text = text_for_speech(phrase)
        while text not in READY_SPEECH:
            try:
                if phrase == OWNER_GREETING:
                    pcm = wav_to_native_pcm(greeting_wav.read_bytes())
                else:
                    pcm = await asyncio.to_thread(controller._primary_voice, text)
                pcm = controller._require_real_pcm(pcm, 'fixed-speech', text)
                READY_SPEECH[text] = await asyncio.to_thread(tempo_pcm, pcm, config.speech_speed)
            except Exception as error:  # the speech service starts later than this one
                _log(f'fixed speech is not ready ({type(error).__name__})')
                await asyncio.sleep(10)
    _log(f'fixed speech is ready: {len(READY_SPEECH)} phrases')

# REMOVE_AFTER 2027-03-31: retire Python gateway orchestration/listener ownership after the native supervisor owns every migrated call lane;
# keep compatibility entrypoints and bounded protocol/model adapters; do not remove policy or live transport on this date blindly.
async def run(host: str, port: int, socket_path: Path, control_socket_path: Path,
              *, cleanup_stale_calls: bool = True) -> None:
    config = BackendConfig.from_environment()
    if cleanup_stale_calls:
        await asyncio.to_thread(_cleanup_stale_call_channels)
    await asyncio.to_thread(LocalSpeechPipeline(config).warm)
    broker = EventBroker(socket_path)
    socket_path.parent.mkdir(parents=True, exist_ok=True)
    socket_path.unlink(missing_ok=True)
    event_server = await asyncio.start_unix_server(broker.accept, path=str(socket_path))
    if config.fast_agent_enabled:
        from agentcall_fast_agent_worker import keep_in_memory
        threading.Thread(target=keep_in_memory, daemon=True, args=(
            worker_python(config), worker_environment(config.llm_api_key), config.fast_agent_home)).start()
    os.chmod(socket_path, 0o660)
    os.chown(socket_path, -1, grp.getgrnam(config.control_group).gr_gid)
    prepared_calls: dict[str, PreparedCall] = {}
    controller = CallController(config, prepared_calls, audio_port=port, event_broker=broker)
    control_socket_path.unlink(missing_ok=True)
    control_server = await asyncio.start_unix_server(
        controller.accept, path=str(control_socket_path)
    )
    os.chmod(control_socket_path, 0o660)
    os.chown(control_socket_path, -1, grp.getgrnam(config.control_group).gr_gid)
    incoming_path = control_socket_path.with_name('incoming.sock')
    incoming_path.unlink(missing_ok=True)
    incoming_server = await asyncio.start_unix_server(controller.accept_incoming, path=str(incoming_path))
    set_incoming_socket_permissions(incoming_path,config.incoming_socket_gid)
    maintenance_path = control_socket_path.with_name('maintenance.sock')
    maintenance_path.unlink(missing_ok=True)
    maintenance_server = await asyncio.start_unix_server(controller.accept_maintenance, path=str(maintenance_path))
    os.chmod(maintenance_path, 0o600)
    audio_server = await asyncio.start_server(
        controller.accept_audio,
        host,
        port,
    )
    async with event_server, control_server, incoming_server, maintenance_server, audio_server:
        await asyncio.gather(
            event_server.serve_forever(),
            control_server.serve_forever(),
            incoming_server.serve_forever(),
            maintenance_server.serve_forever(),
            audio_server.serve_forever(),
            keep_tempo_warm(config.speech_speed),
            prepare_fixed_speech(config),
        )


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=9092)
    parser.add_argument("--event-socket", type=Path, default=Path("/run/agentcall/gatewayd.sock"))
    parser.add_argument(
        "--control-socket",
        type=Path,
        default=Path("/run/agentcall/control.sock"),
    )
    parser.add_argument("--skip-stale-call-cleanup", action="store_true")
    args = parser.parse_args()
    signal.signal(signal.SIGPIPE, signal.SIG_IGN)
    asyncio.run(run(args.host, args.port, args.event_socket, args.control_socket,
                    cleanup_stale_calls=not args.skip_stale_call_cleanup))
