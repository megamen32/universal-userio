"""Existing Android speech synthesis adapter."""

from __future__ import annotations

import base64
import json
import os
import subprocess
import threading

from .pcm import wav_to_native_pcm


PHONE_TTS_LOCK = threading.Lock()

def _phone_ssh_route() -> list:
    """The route to the phone, when the phone tunnel ends on another host.

    The S21 tunnel lands on the host that owns the phone. A mesh node has no
    local tunnel, so without the configured jump the synthesis fails and the
    call drops to the local engine. The route is named by the environment
    instead of being hardcoded, so the same code works on the owner host and
    on a node.
    """
    route = []
    config = os.environ.get("AGENTCALL_PHONE_TTS_SSH_CONFIG", "").strip()
    jump = os.environ.get("AGENTCALL_PHONE_TTS_SSH_JUMP", "").strip()
    if config:
        route += ["-F", config]
    if jump:
        route += ["-J", jump]
    return route


def phone_ssh_command(command: str, *, connect_timeout: int) -> list[str]:
    """Build the device command using a deployment-owned SSH profile."""
    target = os.environ.get("AGENTCALL_PHONE_SSH_TARGET", "").strip()
    if not target or target.startswith("-") or any(c.isspace() for c in target):
        raise RuntimeError("phone SSH target is not configured")
    return [
        "ssh", *_phone_ssh_route(), "-o", "BatchMode=yes",
        "-o", "StrictHostKeyChecking=yes", "-o", f"ConnectTimeout={connect_timeout}",
        "-o", "LogLevel=ERROR", target, command,
    ]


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
