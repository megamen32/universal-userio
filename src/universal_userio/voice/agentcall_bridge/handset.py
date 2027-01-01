"""Deployment-owned handset SSH transport for recovery and speech."""

from __future__ import annotations

import os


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
