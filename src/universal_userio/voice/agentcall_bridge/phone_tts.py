"""Existing Android speech synthesis adapter."""

from __future__ import annotations

import base64
import json
import subprocess
import threading

from .handset import phone_ssh_command
from .pcm import wav_to_native_pcm


PHONE_TTS_LOCK = threading.Lock()


def synthesize_phone_android(text: str) -> bytes:
    """Use the phone's installed Google engine, with a bounded shared lease."""
    encoded = base64.b64encode(text.encode()).decode()
    command = phone_ssh_command(
        "su -c 'CLASSPATH=/data/local/tmp/phone-tts.dex "
        f"app_process /system/bin PhoneTts {encoded}'", connect_timeout=5,
    )
    with PHONE_TTS_LOCK:
        claim = subprocess.run(
            ["/usr/local/bin/s21-lease", "acquire", "--actor-type", "system",
             "--owner", "system:agentcall-tts-google",
             "--purpose", "Android voice synthesis", "--minutes", "3"],
            capture_output=True, text=True, timeout=10,
        )
        if claim.returncode != 0:
            raise RuntimeError("Android TTS deferred: S21 lease is busy")
        lease_id = json.loads(claim.stdout)["lease_id"]
        try:
            result = subprocess.run(
                command, capture_output=True, timeout=27,
            )
        finally:
            subprocess.run(["/usr/local/bin/s21-lease", "release", lease_id],
                           capture_output=True, timeout=10)
    if result.returncode != 0:
        raise RuntimeError("Android TTS engine failed")
    wav = base64.b64decode(b"".join(result.stdout.split()), validate=True)
    return wav_to_native_pcm(wav)
