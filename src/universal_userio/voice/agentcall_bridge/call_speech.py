"""Per-call speech rendering and configured fallback tiers."""

from __future__ import annotations

from pathlib import Path
import asyncio
import base64
import json
import os
import socket
import subprocess
import threading
import urllib.error

from .events import _log
from .pcm import _require_real_pcm as validate_pcm
from .pcm import wav_to_native_pcm, wav_to_pcm8k
from .phone_tts import PHONE_TTS_LOCK
from .prompts import READY_SPEECH
from .speech_http import _request
from .speech_text import text_for_speech
from .tempo import tempo_pcm


class CallSpeech:
    def __init__(self, config, *, synthesize):
        self.config = config
        self.synthesize = synthesize
        self.primary_voice_slot = threading.BoundedSemaphore(1)

    def _synthesize_shim(self, text: str) -> bytes:
        body = urllib.parse.urlencode(
            {"text": text, "language": "Russian", "engine": "espeak"}
        ).encode()
        wav, _ = _request(
            self.config.tts_fallback_url,
            data=body,
            headers={"Content-Type": "application/x-www-form-urlencoded"},
            timeout=10,
        )
        return wav_to_pcm8k(wav)

    def _synthesize_phone_minimax(self, text: str) -> bytes:
        """2026-09-27 operator order: MiniMax TTS executed ON the S21 phone
        (Termux, pure shell) so the call voice survives .190/GPU loss and even
        an ISP outage (phone egress over 4G; its DNS is flaky -> raw IP via
        curl --resolve, ip resolved here and cached). Transport: the phone's
        reverse SSH tunnel on 127.0.0.1:22220; Windows/ADB is not involved.
        Returns 8k pcm like every other tier.
        Host: AGENTCALL_TTS_MINIMAX_HOST (must match the phone's
        ~/.minimax_host). IPv4 ONLY: the Akamai IPv6 edge silently truncates
        the request body over the carrier path (34 of 209 chars synthesized,
        audio_len=2600) while IPv4 returns full audio."""
        host = os.environ.get("AGENTCALL_TTS_MINIMAX_HOST", "api.minimaxi.com")
        ip = ""
        try:
            ip = socket.getaddrinfo(host, 443, socket.AF_INET)[0][4][0]
            Path("/var/lib/agentcall/minimax_ip").write_text(ip)
        except Exception:
            cache = Path("/var/lib/agentcall/minimax_ip")
            if cache.exists():
                ip = cache.read_text().strip()
        if not ip or ":" in ip:
            raise RuntimeError(f"no usable api v4 ip for {host} (got {ip!r})")
        inner = (
            "run-as com.termux sh /data/data/com.termux/files/home/minimax_tts.sh "
            + base64.b64encode(text.encode()).decode() + " " + ip
        )
        key = "/home/roomhacker/.ssh/phone_gateway_ed25519"
        if not Path(key).exists():
            raise RuntimeError("phone tts: reverse-ssh key is missing")
        # prepare() synthesizes the alert and attention phrase concurrently,
        # while the phone script uses shared temporary files. Serialize only
        # this phone-side step so the two requests cannot corrupt each other.
        with PHONE_TTS_LOCK:
            claim = subprocess.run(
                ["/usr/local/bin/s21-lease", "acquire", "--actor-type", "system",
                 "--owner", "system:agentcall-tts",
                 "--purpose", "Incident voice synthesis", "--minutes", "3"],
                capture_output=True, text=True, timeout=10,
            )
            if claim.returncode != 0:
                raise RuntimeError("phone TTS deferred: S21 lease is busy")
            lease_id = json.loads(claim.stdout)["lease_id"]
            try:
                result = subprocess.run(
                    ["ssh", "-i", key, "-p", "22220",
                     "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=no",
                     "-o", "ConnectTimeout=8", "-o", "LogLevel=ERROR",
                     "phone@127.0.0.1", f"su -c '{inner}'"],
                    capture_output=True, timeout=140,
                )
            finally:
                subprocess.run(
                    ["/usr/local/bin/s21-lease", "release", lease_id],
                    capture_output=True, timeout=10,
                )
        out = result.stdout.decode(errors="replace")
        err = result.stderr.decode(errors="replace")
        if result.returncode != 0 or "MINIMAX_ERROR" in out + err or len(out.strip()) < 200:
            raise RuntimeError(
                "phone tts: " + ((out + err).strip()[:160] or "empty response"))
        wav = base64.b64decode("".join(out.split()))
        if len(wav) < 100 or wav[:4] != b"RIFF":
            raise RuntimeError("phone tts: bad wav payload")
        return wav_to_pcm8k(wav)

    _require_real_pcm = staticmethod(validate_pcm)

    def _synthesize_silero(self, text: str) -> bytes:
        """CPU Silero tier on agentcall-tts-local (127.0.0.1:30802)."""
        body = urllib.parse.urlencode(
            {"text": text, "language": "Russian", "engine": "silero"}
        ).encode()
        wav, _ = _request(
            os.environ.get(
                "AGENTCALL_TTS_SILERO_URL", "http://127.0.0.1:30802/synthesize"
            ),
            data=body,
            headers={"Content-Type": "application/x-www-form-urlencoded"},
            timeout=10,
        )
        return wav_to_native_pcm(wav)

    def _primary_voice(self, text):
        # A timed-out to_thread job can still hold the phone TTS lease. Do not
        # accumulate additional waiting native jobs behind it for every phrase.
        if not self.primary_voice_slot.acquire(blocking=False):
            raise RuntimeError('primary voice synthesis still in flight')
        try:
            return self.synthesize(text)
        finally:
            self.primary_voice_slot.release()

    async def _synthesize_with_fallback(self, text: str) -> bytes:
        text = text_for_speech(text)
        # Use the configured voice for both prepared alerts and live replies;
        # cleanup happens once here before every primary and fallback tier.
        ready = READY_SPEECH.get(text)
        if ready is not None and ready.applied_speed == self.config.speech_speed:
            return ready
        try:
            pcm = await asyncio.wait_for(
                asyncio.to_thread(self._primary_voice, text),
                timeout=self.config.tts_primary_timeout,
            )
            return self._require_real_pcm(pcm, "configured-primary", text)
        except Exception as error:
            _log(
                "tts configured primary failed "
                f"({type(error).__name__}: {str(error)[:90]})"
            )
        if os.environ.get("AGENTCALL_TTS_PHONE_FALLBACK", "0") == "1":
            try:
                pcm = await asyncio.wait_for(
                    asyncio.to_thread(self._synthesize_phone_minimax, text),
                    timeout=150,
                )
                return self._require_real_pcm(pcm, "phone-minimax-fallback", text)
            except Exception as perr:
                _log(
                    "tts phone-minimax fallback failed "
                    f"({type(perr).__name__}: {str(perr)[:120]})"
                )
        else:
            _log("tts phone-minimax fallback disabled by env")
        try:
            # 2026-09-27: CPU Silero tier (agentcall-tts-local :30802) -- no
            # GPU, no internet needed; survives .190 loss and ISP outage.
            pcm = await asyncio.wait_for(
                asyncio.to_thread(self._synthesize_silero, text),
                timeout=12,
            )
            return self._require_real_pcm(pcm, "silero-retry", text)
        except Exception as serr:
            _log(
                "tts silero retry failed "
                f"({type(serr).__name__}: {str(serr)[:90]}) -> espeak shim"
            )
        pcm = await asyncio.to_thread(self._synthesize_shim, text)
        return self._require_real_pcm(pcm, "espeak-fallback", text)

    def _render_greeting(self, pcm: bytes) -> bytes:
        """Give the greeting its final tempo before dialing.

        The first ffmpeg start after an idle day can take longer than its limit.
        In a call that means silence, so a cold start has to happen here.
        """
        for attempt in range(3):
            try:
                return tempo_pcm(pcm, self.config.speech_speed)
            except subprocess.TimeoutExpired:
                _log(f"greeting tempo timed out attempt={attempt + 1}")
        raise RuntimeError("greeting audio could not be prepared")
