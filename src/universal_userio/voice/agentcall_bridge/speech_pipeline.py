"""Local STT, model and TTS service adapters."""

from __future__ import annotations

from dataclasses import replace
import http.client
import json
import re
import threading
import time
import urllib.error
import urllib.request
try:
    from universal_userio.voice.stt_provider import select as select_stt, transcript_events
except ModuleNotFoundError:  # Native standalone voice payload ships sibling modules.
    from stt_provider import select as select_stt, transcript_events

from .config import BackendConfig
from .events import _log
from .pcm import is_digital_silence as pcm_is_digital_silence
from .pcm import pcm_to_wav, resample_pcm16, wav_to_native_pcm, wav_to_pcm8k
from .phone_tts import synthesize_phone_android
from .provider import VoiceModelRefused, VoiceProviderRouter
from .recognition import HeardText, heard_by_small_model
from .speech_http import _multipart, _request


STT_WAV_SAMPLE_RATE = 48_000

class LocalSpeechPipeline:
    is_digital_silence=staticmethod(pcm_is_digital_silence)
    def __init__(self, config: BackendConfig):
        self.config = config
        self.phone_tts = None
        self.phone_tts_lock = threading.RLock()
        self.voice_closed = False
        self.history: list[dict[str, str]] = [
            {"role": "system", "content": config.system_prompt}
        ]

    def warm_voice(self):
        if self.config.tts_provider != 'android-phone':return
        try:
            from agentcall_phone_tts import WarmPhoneTts
            with self.phone_tts_lock:
                if self.voice_closed:return
                if self.phone_tts is None:self.phone_tts=WarmPhoneTts()
                self.phone_tts.warm()
        except Exception as error:
            _log(f'phone voice prewarm unavailable={type(error).__name__}')

    def close(self):
        self.voice_closed=True
        with self.phone_tts_lock:
            if self.phone_tts is not None:
                self.phone_tts.close();self.phone_tts=None

    def transcribe(self, pcm: bytes, *, on_delta=None) -> str:
        # Constant DC and one-quantum digital silence contain no speech.
        # Do not use a volume threshold: quiet varying caller speech is kept.
        if self.is_digital_silence(pcm):
            return ''
        stt_pcm, _ = resample_pcm16(pcm, 8_000, STT_WAV_SAMPLE_RATE, None)
        body, content_type = _multipart(
            {
                "model": self.config.stt_model,
                **({'stream': 'true'} if self.config.stt_stream else {}),
                "language": self.config.language,
                "response_format": "json",
                "vad_filter": "true",
                "cache": "false",
            },
            "file",
            "call.wav",
            pcm_to_wav(stt_pcm, STT_WAV_SAMPLE_RATE),
        )
        headers = {"Content-Type": content_type}
        if self.config.stt_api_key:
            headers["Authorization"] = f"Bearer {self.config.stt_api_key}"
        if on_delta and not self.config.stt_stream:
            raise ValueError('streaming STT not enabled')
        if self.config.stt_stream:
            request = urllib.request.Request(self.config.stt_url, data=body, headers=headers)
            with urllib.request.urlopen(request, timeout=self.config.request_timeout) as response:
                for event in transcript_events(response):
                    if event['type'] == 'transcript.text.done':
                        return event['text'].strip()
                    if on_delta:
                        on_delta(event['delta'])
        raw, _ = _request(
            self.config.stt_url,
            data=body,
            headers=headers,
            timeout=self.config.request_timeout,
        )
        answer = json.loads(raw)
        return HeardText(str(answer.get("text", "")).strip(), rough=heard_by_small_model(answer))

    def reply(self, text: str) -> str:
        self.history.append({"role": "user", "content": text})
        router = VoiceProviderRouter(self.config)
        fallback_route = None
        if self.config.llm_provider == "openai-compatible" and self.config.fast_agent_fallback_enabled:
            route = router._provider_route()
            primary = (self.config.fast_agent_model, self.config.fast_agent_base_url, self.config.llm_api_key)
            if route != primary:
                fallback_route = route

        def request(route=None):
            url, api_key = self.config.llm_url, self.config.llm_api_key
            if self.config.llm_provider == "ollama":
                request_payload = {
                    "model": self.config.llm_model,
                    "messages": self.history,
                    "stream": False,
                    "think": False,
                    "keep_alive": "30m",
                    "options": {"temperature": 0.2, "num_predict": 100},
                }
            elif self.config.llm_provider == "openai-compatible":
                request_payload = {
                    "model": self.config.llm_model,
                    "messages": self.history,
                    "stream": False,
                    "temperature": 0.2,
                    "max_completion_tokens": self.config.llm_max_completion_tokens,
                    "reasoning_effort": self.config.llm_reasoning_effort,
                }
                if route is not None:
                    if self.config.llm_reasoning_effort not in {"low", "high", "max"}:
                        raise ValueError("unsupported GLM fallback reasoning effort")
                    # Raw API needs the actual model, never an SDK overlay alias.
                    url = route[1].rstrip('/') + '/chat/completions'
                    api_key = route[2]
                    request_payload.update(model=self.config.llm_fallback_model, temperature=1,
                                           max_tokens=request_payload.pop('max_completion_tokens'))
            else:
                raise ValueError(f"unknown LLM provider: {self.config.llm_provider}")
            payload = json.dumps(request_payload, ensure_ascii=False).encode()
            headers = {"Content-Type": "application/json"}
            if api_key:
                headers["Authorization"] = f"Bearer {api_key}"
            for attempt in range(2):
                try:
                    return _request(url, data=payload, headers=headers, timeout=self.config.request_timeout)
                except (http.client.RemoteDisconnected, ConnectionResetError):
                    if attempt:
                        raise
                    time.sleep(2)

        try:
            raw, _ = request(fallback_route)
        except urllib.error.HTTPError as error:
            if (not self.config.fast_agent_fallback_enabled or fallback_route is not None
                    or self.config.llm_provider != 'openai-compatible'
                    or error.code not in {429, 500, 502, 503, 504, 529}):
                if error.code in {429,500,502,503,504,529}:
                    status=error.code;error.close()
                    raise VoiceModelRefused(status) from None
                raise
            error.close()
            router._mark_primary_unavailable()
            # This raw generation has no tools. A definite provider rejection
            # may select fallback once, with the same prompt and conversation.
            try:
                raw, _ = request(router._fallback_route())
            except urllib.error.HTTPError as refused:
                if refused.code in {429,500,502,503,504,529}:
                    status=refused.code;refused.close()
                    raise VoiceModelRefused(status) from None
                raise
        response = json.loads(raw)
        if self.config.llm_provider == "ollama":
            answer = str(response.get("message", {}).get("content", "")).strip()
        else:
            choices = response.get("choices") or []
            answer = str(choices[0].get("message", {}).get("content", "")).strip() if choices else ""
            answer = re.sub(r"<think>.*?</think>\s*", "", answer, flags=re.DOTALL).strip()
        if not answer:
            raise RuntimeError(f"{self.config.llm_provider} returned an empty answer")
        self.history.append({"role": "assistant", "content": answer})
        return answer

    def warm(self) -> None:
        if self.config.llm_provider != "ollama":
            return
        payload = json.dumps(
            {
                "model": self.config.llm_model,
                "prompt": "",
                "stream": False,
                "keep_alive": "30m",
            }
        ).encode()
        _request(
            self.config.llm_url.replace("/api/chat", "/api/generate"),
            data=payload,
            headers={"Content-Type": "application/json"},
            timeout=self.config.request_timeout,
        )

    def opening(self, message: str, context: str) -> str:
        generator = LocalSpeechPipeline(replace(
            self.config,
            system_prompt=(
                "Ты сам звонишь владельцу по указанному поводу. Сформулируй "
                "свою первую реплику для телефонного разговора по-русски: "
                "не больше двух коротких предложений и 120 символов. "
                "Выбери главное; не перечисляй весь план проверки и "
                "инструкции. Подробности оставь для следующих вопросов. "
                "Скажи конкретно, что произошло, текущее состояние и зачем "
                "нужен человек. Используй только известные факты. "
                "Говори от своего лица. При проверке твоего голоса "
                "спрашивай, слышно ли меня. "
                "Не задавай человеку вопрос, что сломалось. Код ошибки сохраняй точно, а сайт и сервис "
                "называй по-русски как их говорят: Apple — Эйпл, bezrabotnyi.com — безработный точка ком. "
                "Не читай внутренние идентификаторы без диагностического значения. Не представляйся "
                "безличным тестом связи. После этой реплики ты будешь "
                "слушать вопросы, поэтому не прощайся."
            ),
        ))
        return generator.reply(
            f"Уведомление: {message}\nКонтекст звонка: {context}"
        )[:600].strip()

    def synthesize(self, text: str) -> bytes:
        if self.config.tts_provider == "android-phone":
            with self.phone_tts_lock:
                if self.voice_closed:raise RuntimeError('call voice already closed')
                if self.phone_tts is not None:
                    return wav_to_native_pcm(self.phone_tts.synthesize(text))
            return synthesize_phone_android(text)
        if self.config.tts_provider == "minimax":
            payload = json.dumps(
                {
                    "model": self.config.tts_model,
                    "text": text,
                    "stream": False,
                    "language_boost": "Russian",
                    "output_format": "hex",
                    "voice_setting": {
                        "voice_id": self.config.tts_voice_id,
                        "speed": 1.0,
                        "vol": 1.0,
                        "pitch": 0,
                    },
                    "audio_setting": {
                        "sample_rate": 8_000,
                        "bitrate": 128_000,
                        "format": "wav",
                        "channel": 1,
                    },
                },
                ensure_ascii=False,
            ).encode()
            headers = {"Content-Type": "application/json"}
            if self.config.tts_api_key:
                headers["Authorization"] = f"Bearer {self.config.tts_api_key}"
            raw, _ = _request(
                self.config.tts_url,
                data=payload,
                headers=headers,
                timeout=self.config.request_timeout,
            )
            response = json.loads(raw)
            status = response.get("base_resp", {}).get("status_code")
            if status != 0:
                raise RuntimeError(f"MiniMax TTS failed with status {status}")
            audio_hex = str(response.get("data", {}).get("audio", ""))
            if not audio_hex:
                raise RuntimeError("MiniMax TTS returned empty audio")
            return wav_to_pcm8k(bytes.fromhex(audio_hex))
        body = urllib.parse.urlencode(
            {"text": text, "language": "Russian", "engine": self.config.tts_engine}
        ).encode()
        if self.config.tts_provider == "qwen-warm":
            wav, _ = _request(
                self.config.tts_url,
                data=body,
                headers={"Content-Type": "application/x-www-form-urlencoded"},
                timeout=self.config.request_timeout,
            )
            return wav_to_native_pcm(wav)
        if self.config.tts_provider != "qwen-site":
            raise ValueError(f"unknown TTS provider: {self.config.tts_provider}")
        headers = {
            "Content-Type": "application/x-www-form-urlencoded",
            "x-tts-uid": self.config.tts_uid,
        }
        raw, _ = _request(
            self.config.tts_url.rstrip("/") + "/api/speak",
            data=body,
            headers=headers,
            timeout=self.config.request_timeout,
        )
        audio_url = str(json.loads(raw)["audio_url"])
        wav, _ = _request(
            self.config.tts_url.rstrip("/") + audio_url,
            headers={"x-tts-uid": self.config.tts_uid},
            timeout=self.config.request_timeout,
        )
        return wav_to_native_pcm(wav)

    def stream_synthesize(self, text: str):
        if self.config.tts_provider != "minimax":
            yield self.synthesize(text)
            return
        payload = json.dumps(
            {
                "model": self.config.tts_model,
                "text": text,
                "stream": True,
                "stream_options": {"exclude_aggregated_audio": True},
                "language_boost": "Russian",
                "voice_setting": {
                    "voice_id": self.config.tts_voice_id,
                    "speed": 1.0,
                    "vol": 1.0,
                    "pitch": 0,
                },
                "audio_setting": {
                    "sample_rate": 8_000,
                    "format": "pcm",
                    "channel": 1,
                },
            },
            ensure_ascii=False,
        ).encode()
        headers = {"Content-Type": "application/json", "Accept": "text/event-stream"}
        if self.config.tts_api_key:
            headers["Authorization"] = f"Bearer {self.config.tts_api_key}"
        request = urllib.request.Request(self.config.tts_url, data=payload, headers=headers)
        with urllib.request.urlopen(request, timeout=self.config.request_timeout) as response:
            for raw_line in response:
                line = raw_line.decode(errors="replace").strip()
                if not line.startswith("data:"):
                    continue
                value = line[5:].strip()
                if value == "[DONE]":
                    break
                event = json.loads(value)
                audio_hex = str((event.get("data") or {}).get("audio") or "")
                if audio_hex:
                    yield bytes.fromhex(audio_hex)
