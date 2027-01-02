"""Runtime configuration read at the process boundary."""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
import os
import re
try:
    from universal_userio.voice.stt_provider import select as select_stt, transcript_events
except ModuleNotFoundError:  # Native standalone voice payload ships sibling modules.
    from stt_provider import select as select_stt, transcript_events



DEFAULT_SPEECH_SPEED = 1.5

@dataclass(frozen=True)
class BackendConfig:
    stt_url: str
    stt_api_key: str
    llm_provider: str
    llm_url: str
    llm_model: str
    llm_api_key: str
    llm_max_completion_tokens: int
    tts_url: str
    tts_api_key: str
    tts_model: str
    tts_voice_id: str
    tts_uid: str
    tts_engine: str
    tts_provider: str
    tts_fallback_url: str
    tts_primary_timeout: float
    language: str
    system_prompt: str
    greeting: str
    attention_prompt: str
    greeting_wav: str
    end_silence_seconds: float
    vad_threshold: int
    vad_soft_threshold: int
    vad_soft_start_seconds: float
    idle_timeout_seconds: float
    outbound_target: str
    control_group: str
    request_timeout: float
    fast_agent_enabled: bool
    fast_agent_bin: str
    fast_agent_python: str
    fast_agent_mcp_script: str
    fast_agent_model: str
    fast_agent_base_url: str
    fast_agent_timeout: int
    llm_reasoning_effort: str = "low"
    llm_reasoning_deep_effort: str = "high"
    fast_agent_home: str = "/usr/local/lib/agentcall/fast-agent-home"
    incoming_greeting_wav: str = "/usr/local/lib/agentcall/incoming-greeting.wav"
    fast_agent_herder_url: str = "http://127.0.0.1:18787/mcp"
    fast_agent_provider_chain_enabled: bool = False
    fast_agent_fallback_enabled: bool = False
    fast_agent_fallback_base_url: str = ""
    fast_agent_fallback_model: str = "voice-zai"
    fast_agent_fallback_key_file: str = ""
    llm_fallback_model: str = "glm-5.3-flash"
    fast_agent_primary_probe_model: str = "MiniMax-M3.1-Flash-Preview"
    fast_agent_probe_timeout: float = 3.0
    fast_agent_provider_backoff: int = 60
    # Opt in with the registered UserIO phone account ID, e.g. phone100.
    peer_account_ref: str = ""
    speech_speed: float = DEFAULT_SPEECH_SPEED
    # The voice turn streams a model answer from the Secretary SDK and
    # can stay silent for longer than the global per-request deadline
    # before its terminal event arrives. Only the voice turn of a call
    # uses this deadline; every other path keeps the global one.
    voice_request_timeout: float = 120.0
    incoming_socket_gid: int | None = None
    stt_model: str = 'whisper-1'
    stt_stream: bool = False
    stt_legacy_socket: str = ''

    @classmethod
    def from_environment(cls) -> "BackendConfig":
        stt = select_stt(os.environ, voice=True)
        incoming_gid=os.environ.get('AGENTCALL_INCOMING_SOCKET_GID')
        if incoming_gid is not None and (not re.fullmatch(r'[1-9][0-9]{0,9}',incoming_gid)
                                          or int(incoming_gid)>2147483647):
            raise ValueError('incoming socket GID must be a positive numeric group ID')
        speech_speed = float(os.getenv('AGENTCALL_SPEECH_SPEED', str(DEFAULT_SPEECH_SPEED)))
        if not 0.5 <= speech_speed <= 2.0:
            raise ValueError('speech speed must be between 0.5 and 2.0')
        voice_timeout = float(os.getenv("AGENTCALL_VOICE_REQUEST_TIMEOUT", "120"))
        if voice_timeout <= 0:
            raise ValueError('voice request timeout must be positive')
        effort = os.getenv("AGENTCALL_LLM_REASONING_EFFORT", "low")
        deep_effort = os.getenv("AGENTCALL_LLM_REASONING_DEEP_EFFORT", "high")
        if effort not in {"low", "medium", "high", "xhigh", "max"} or deep_effort not in {"low", "medium", "high", "xhigh", "max"}:
            raise ValueError("unsupported MiniMax reasoning effort")
        return cls(
            speech_speed=speech_speed,
            peer_account_ref=os.getenv("AGENTCALL_PEER_ACCOUNT_REF", ""),
            fast_agent_provider_chain_enabled=os.getenv("AGENTCALL_FAST_AGENT_PROVIDER_CHAIN_ENABLED", "0") == "1",
            fast_agent_fallback_enabled=os.getenv("AGENTCALL_FAST_AGENT_FALLBACK_ENABLED", "0") == "1",
            fast_agent_fallback_base_url=os.getenv("AGENTCALL_FAST_AGENT_FALLBACK_BASE_URL", ""),
            fast_agent_fallback_model=os.getenv("AGENTCALL_FAST_AGENT_FALLBACK_MODEL", "voice-zai"),
            fast_agent_fallback_key_file=os.getenv("AGENTCALL_FAST_AGENT_FALLBACK_KEY_FILE", ""),
            llm_fallback_model=os.getenv("AGENTCALL_LLM_FALLBACK_MODEL", "glm-5.3-flash"),
            fast_agent_primary_probe_model=os.getenv("AGENTCALL_FAST_AGENT_PRIMARY_PROBE_MODEL", "MiniMax-M3.1-Flash-Preview"),
            fast_agent_probe_timeout=max(1.0, min(5.0, float(os.getenv("AGENTCALL_FAST_AGENT_PROBE_TIMEOUT", "3")))),
            fast_agent_provider_backoff=max(10, min(300, int(os.getenv("AGENTCALL_FAST_AGENT_PROVIDER_BACKOFF", "60")))),
            llm_reasoning_effort=effort,
            llm_reasoning_deep_effort=deep_effort,
            fast_agent_home=os.getenv("AGENTCALL_FAST_AGENT_HOME", "/usr/local/lib/agentcall/fast-agent-home"),
            stt_url=stt.url, stt_api_key=stt.key, stt_model=stt.model,
            stt_stream=stt.streaming, stt_legacy_socket=stt.legacy_socket,
            llm_provider=os.getenv("AGENTCALL_LLM_PROVIDER", "ollama"),
            # Explicit deployment setting; never default to a private host.
            llm_url=os.getenv("AGENTCALL_LLM_URL", ""),
            llm_model=os.getenv("AGENTCALL_LLM_MODEL", "qwen3:4b-instruct"),
            llm_api_key=os.getenv("AGENTCALL_LLM_API_KEY", ""),
            llm_max_completion_tokens=int(
                os.getenv("AGENTCALL_LLM_MAX_COMPLETION_TOKENS", "2048")
            ),
            tts_url=os.getenv(
                "AGENTCALL_TTS_URL", "http://127.0.0.1:30802/synthesize"
            ),
            tts_api_key=os.getenv(
                "AGENTCALL_TTS_API_KEY", os.getenv("AGENTCALL_LLM_API_KEY", "")
            ),
            tts_model=os.getenv("AGENTCALL_TTS_MODEL", "speech-2.8-turbo"),
            tts_voice_id=os.getenv(
                "AGENTCALL_TTS_VOICE_ID", "Russian_ReliableMan"
            ),
            tts_uid=os.getenv("AGENTCALL_TTS_UID", "agentcallvoice0001"),
            tts_engine=os.getenv("AGENTCALL_TTS_ENGINE", "qwen"),
            tts_provider=os.getenv("AGENTCALL_TTS_PROVIDER", "qwen-warm"),
            tts_fallback_url=os.getenv(
                "AGENTCALL_TTS_FALLBACK_URL",
                "http://127.0.0.1:30801/synthesize",
            ),
            tts_primary_timeout=float(
                os.getenv("AGENTCALL_TTS_PRIMARY_TIMEOUT", "12")
            ),
            language=os.getenv("AGENTCALL_LANGUAGE", "ru"),
            system_prompt=os.getenv(
                "AGENTCALL_SYSTEM_PROMPT",
                "Ты голосовой помощник в телефонном звонке. Отвечай по-русски, "
                "естественно и очень кратко: не больше двух предложений.",
            ),
            greeting=os.getenv(
                "AGENTCALL_GREETING",
                "Здравствуйте! Это локальный ИИ-помощник. Скажите что-нибудь после сигнала.",
            ),
            attention_prompt=os.getenv(
                "AGENTCALL_ATTENTION_PROMPT", "Алло, алло, алло."
            ),
            greeting_wav=os.getenv("AGENTCALL_GREETING_WAV", ""),
            incoming_greeting_wav=os.getenv('AGENTCALL_INCOMING_GREETING_WAV',
                str(Path(os.getenv('AGENTCALL_ASSET_ROOT','/usr/local/lib/agentcall'))/'incoming-greeting.wav')),
            end_silence_seconds=float(
                os.getenv("AGENTCALL_END_SILENCE_SECONDS", "0.3")
            ),
            vad_threshold=int(os.getenv("AGENTCALL_VAD_THRESHOLD", "240")),
            vad_soft_threshold=int(
                os.getenv("AGENTCALL_VAD_SOFT_THRESHOLD", "80")
            ),
            vad_soft_start_seconds=float(
                os.getenv("AGENTCALL_VAD_SOFT_START_SECONDS", "0.3")
            ),
            idle_timeout_seconds=float(
                os.getenv("AGENTCALL_IDLE_TIMEOUT_SECONDS", "20")
            ),
            outbound_target=os.getenv("AGENTCALL_OUTBOUND_TARGET", ""),
            control_group=os.getenv(
                "AGENTCALL_CONTROL_GROUP", "notification-center"
            ),
            request_timeout=float(os.getenv("AGENTCALL_REQUEST_TIMEOUT", "90")),
            voice_request_timeout=voice_timeout,
            incoming_socket_gid=int(incoming_gid) if incoming_gid is not None else None,
            fast_agent_enabled=os.getenv("AGENTCALL_FAST_AGENT_ENABLED", "1") == "1",
            fast_agent_bin=os.getenv(
                "AGENTCALL_FAST_AGENT_BIN", str(Path.home() / ".local/bin/fast-agent")
            ),
            fast_agent_python=os.getenv(
                "AGENTCALL_FAST_AGENT_PYTHON",
                str(Path.home() / ".local/share/uv/tools/fast-agent-mcp/bin/python"),
            ),
            fast_agent_mcp_script=os.getenv(
                "AGENTCALL_FAST_AGENT_MCP_SCRIPT",
                "/usr/local/lib/agentcall/agentcall_session_mcp.py",
            ),
            fast_agent_model=os.getenv(
                "AGENTCALL_FAST_AGENT_MODEL", "voice-minimax"
            ),
            fast_agent_base_url=os.getenv(
                "AGENTCALL_FAST_AGENT_BASE_URL", "https://api.minimax.io/v1"
            ),
            fast_agent_timeout=max(
                5, min(45, int(os.getenv("AGENTCALL_FAST_AGENT_TIMEOUT", "25")))
            ),
        )
