"""Asterisk and handset transport boundary."""

from __future__ import annotations

from pathlib import Path
import asyncio
import json
import re
import subprocess
import time

from .events import _log


GATEWAY_RECONNECT_COMMAND = "am startservice -a com.callagent.gateway.RECONNECT -n com.callagent.gateway/.service.GatewayService"

def _cleanup_stale_call_channels() -> None:
    """2026-09-26: bridge restarts orphaned live calls; a stale Local/AudioSocket
    channel then holds the S21 gateway app's only line forever (a Sep-19 zombie
    black-holed every later call behind a healthy 'sent' status). Kill them at boot.
    """
    try:
        out = subprocess.run(
            ["/usr/sbin/asterisk", "-rx", "core show channels concise"],
            capture_output=True, timeout=10,
        ).stdout.decode(errors="replace")
    except Exception:
        return
    for raw_line in out.splitlines():
        fields = raw_line.split("!")
        if len(fields) > 6 and fields[0].startswith("Local/") and fields[5] == "AudioSocket":
            subprocess.run(
                ["/usr/sbin/asterisk", "-rx", f"channel request hangup {fields[0]}"],
                capture_output=True, timeout=10,
            )
            _log(f"startup cleanup: hung up stale {fields[0]}")

async def request_asterisk_hangup(call_id: str) -> None:
    """Terminate only the Local channel that owns this AudioSocket UUID."""
    show = await asyncio.create_subprocess_exec(
        "/usr/sbin/asterisk",
        "-rx",
        "core show channels concise",
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.DEVNULL,
    )
    stdout, _ = await show.communicate()
    if show.returncode != 0:
        return
    for raw_line in stdout.decode(errors="replace").splitlines():
        fields = raw_line.split("!")
        if (
            len(fields) > 6
            and fields[0].startswith(("Local/", "SIP/gateway-s21-"))
            and fields[5] == "AudioSocket"
            and fields[6].split(",", 1)[0] == call_id
        ):
            process = await asyncio.create_subprocess_exec(
                "/usr/sbin/asterisk",
                "-rx",
                f"channel request hangup {fields[0]}",
                stdout=asyncio.subprocess.DEVNULL,
                stderr=asyncio.subprocess.DEVNULL,
            )
            await process.communicate()
            return


def sip_answered_for_call(channels: str, call_id: str) -> bool:
    """Match one AudioSocket UUID to its paired, genuinely answered SIP leg."""
    rows = [line.split("!") for line in channels.splitlines() if line]
    audio_channel = next(
        (
            row[0]
            for row in rows
            if len(row) > 6
            and row[5] == "AudioSocket"
            and row[6].split(",", 1)[0] == call_id
        ),
        "",
    )
    if not audio_channel.endswith(";1"):
        return any(row[0] == audio_channel and audio_channel.startswith('SIP/gateway-s21-')
                   and row[4] == 'Up' for row in rows)
    paired_name = audio_channel[:-1] + "2"
    paired = next((row for row in rows if row[0] == paired_name), None)
    if paired is None or len(paired) <= 12 or not paired[12]:
        return False
    linked_id = paired[12]
    return any(
        len(row) > 12
        and row[0].startswith("SIP/gateway-s21-")
        and row[4] == "Up"
        and row[12] == linked_id
        for row in rows
    )


async def wait_for_sip_answer(
    call_id: str,
    hung_up: asyncio.Event,
    *,
    timeout_seconds: float = 70,
) -> bool:
    deadline = time.monotonic() + timeout_seconds
    while not hung_up.is_set() and time.monotonic() < deadline:
        process = await asyncio.create_subprocess_exec(
            "/usr/sbin/asterisk",
            "-rx",
            "core show channels concise",
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.DEVNULL,
        )
        stdout, _ = await process.communicate()
        if process.returncode == 0 and sip_answered_for_call(
            stdout.decode(errors="replace"), call_id
        ):
            return True
        await asyncio.sleep(0.2)
    return False


class SIPControl:
    def _s21_registered(self) -> bool:
        try:
            out = subprocess.run(
                ["/usr/sbin/asterisk", "-rx", "sip show peers"],
                capture_output=True, timeout=5,
            ).stdout.decode(errors="replace")
        except Exception:
            return False
        return any(
            line.split()[0].startswith("gateway-s21") and " OK (" in line
            for line in out.splitlines()
        )

    def _phone_exec(self, *commands: str, timeout_s: float = 20.0) -> bool:
        """2026-09-26: run root commands on the S21 over the phone's own
        reverse ssh tunnel (phone autossh -> 95.165.165.65:22104 -> this
        host's 127.0.0.1:22220 -> termux sshd + su). Works over mobile data
        with WiFi off; no USB / adb server involved. One shared lease covers
        the whole command sequence so recovery cannot interfere with another
        phone operator."""
        key = "/home/roomhacker/.ssh/phone_gateway_ed25519"
        if not Path(key).exists():
            return False
        try:
            claim = subprocess.run(
                ["/usr/local/bin/s21-lease", "acquire", "--actor-type", "system",
                 "--owner", "system:agentcall-gatewayd",
                 "--purpose", "SIP call recovery", "--minutes", "3"],
                capture_output=True, text=True, timeout=10,
            )
        except Exception:
            return False
        if claim.returncode != 0:
            return False
        try:
            lease_id = json.loads(claim.stdout)["lease_id"]
        except (KeyError, TypeError, json.JSONDecodeError):
            return False
        try:
            for command in commands:
                result = subprocess.run(
                    ["ssh", "-i", key, "-p", "22220",
                     "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=no",
                     "-o", "ConnectTimeout=8", "-o", "LogLevel=ERROR",
                    "phone@127.0.0.1", f"su -c '{command}'"],
                    capture_output=True, timeout=timeout_s,
                )
                if result.returncode != 0:
                    return False
            return True
        except Exception:
            return False
        finally:
            try:
                subprocess.run(
                    ["/usr/local/bin/s21-lease", "release", lease_id],
                    capture_output=True, text=True, timeout=10,
                )
            except Exception:
                _log("guard: could not release S21 recovery lease")

    def _ensure_s21_registered(self, timeout_s: float = 40.0) -> None:
        """2026-09-26: the 4G reg loop disables the S21's WiFi, the phone
        leaves the LAN and the gsm2sip SIP registration dies -- every call
        then fails silently behind a healthy-looking 'sent' status. Before
        originating: if the peer is down, re-enable WiFi and ask the background
        gateway service to reconnect. Primary channel: the phone's own reverse ssh
        tunnel (127.0.0.1:22220, root via su) -- works over mobile data,
        no USB/adb needed. If the lease is busy or the tunnel is unavailable,
        recovery waits without touching the phone through another route."""
        if self._s21_registered():
            return
        kicked = False
        deadline = time.time() + timeout_s
        while time.time() < deadline:
            if self._s21_registered():
                return
            if not kicked:
                if self._phone_exec(
                    "svc wifi enable",
                    GATEWAY_RECONNECT_COMMAND,
                ):
                    _log("guard: S21 reconnect requested over ssh tunnel (no adb)")
                else:
                    _log("guard: S21 recovery skipped (phone busy or tunnel unavailable)")
                kicked = True
            time.sleep(6)

    async def _originate(self, call_id: str) -> None:
        # 2026-09-27: 4G-loop WiFi-off windows run ~2-3 min; a 40s wait
        # gave up mid-window and originated into a dead peer.
        self._ensure_s21_registered(timeout_s=120.0)
        prepared = self.prepared_calls.get(call_id)
        target = (prepared.outbound_target if prepared is not None
                  else self.config.outbound_target).strip()
        if not re.fullmatch(r"\+[1-9][0-9]{7,14}", target):
            raise ValueError("AGENTCALL_OUTBOUND_TARGET is not configured")
        command = (
            f"channel originate Local/{target}@gateway-outbound application "
            f"AudioSocket {call_id},127.0.0.1:{self.audio_port}"
        )
        process = await asyncio.create_subprocess_exec(
            "/usr/sbin/asterisk",
            "-rx",
            command,
            stdout=asyncio.subprocess.PIPE,
            stderr=asyncio.subprocess.PIPE,
        )
        # 2026-09-27: `asterisk -rx` can hang forever (drill 27.09 01:36:
        # "prepare ok" then eternal silence, no session, no error) -- the call
        # dies silently behind a healthy-looking 'sent' status.
        try:
            _stdout, stderr = await asyncio.wait_for(
                process.communicate(), timeout=60
            )
        except asyncio.TimeoutError:
            process.kill()
            raise RuntimeError("Asterisk originate timed out after 60s (hung CLI)")
        if process.returncode != 0:
            raise RuntimeError(
                "Asterisk originate failed: "
                + stderr.decode(errors="replace").strip()[:200]
            )
