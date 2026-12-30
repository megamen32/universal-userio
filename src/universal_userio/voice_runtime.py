"""Pure selection of optional voice workers from runtime configuration."""
from __future__ import annotations

from dataclasses import dataclass
import sys
from collections.abc import Mapping

from .question_call_core import config_from_env, config_ready


@dataclass(frozen=True)
class VoiceRuntimePlan:
    matrix_inbound: bool
    question_phone: bool
    telemost_recorder: bool


def voice_runtime_plan(environment: Mapping[str, str]) -> VoiceRuntimePlan:
    """Enable each optional worker only when its complete config is explicit."""
    accounts = tuple(
        value.strip()
        for value in str(environment.get("USERIO_MATRIX_INBOUND_ACCOUNTS", "")).split(",")
        if value.strip()
    )
    ssh_host = str(environment.get("USERIO_TELEMOST_SSH_HOST", "")).strip()
    telemost = str(environment.get("USERIO_TELEMOST_LOCAL", "")).strip() == "1" or ssh_host in {
        "192.168.2.5",
        "192.168.2.75",
    }
    return VoiceRuntimePlan(
        matrix_inbound=bool(accounts),
        question_phone=config_ready(config_from_env(environment)),
        telemost_recorder=telemost,
    )


def telemost_recorder_command(environment: Mapping[str, str]) -> list[str] | None:
    # Shared pure selection for startup gating and the recorder client.
    if str(environment.get("USERIO_TELEMOST_LOCAL", "")).strip() == "1":
        return [sys.executable, "-m", "universal_userio.telemost.client"]
    host = str(environment.get("USERIO_TELEMOST_SSH_HOST", "")).strip()
    if host not in {"192.168.2.5", "192.168.2.75"}:
        return None
    return [
        "runuser", "-u", "roomhacker", "--", "ssh",
        "-o", "BatchMode=yes", "-o", "ConnectTimeout=5",
        f"roomhacker@{host}", "env",
        "PYTHONPATH=/home/roomhacker/.local/share/userio-telemost/source",
        "/home/roomhacker/.local/share/userio-telemost/venv/bin/python",
        "-m", "universal_userio.telemost.client",
    ]
