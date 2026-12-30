"""Pure selection of optional voice workers from runtime configuration."""
from __future__ import annotations

from dataclasses import dataclass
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
        question_phone=(str(environment.get("USERIO_QUESTION_PHONE_ENABLED", "")).strip() == "1" or config_ready(config_from_env(environment))),
        telemost_recorder=telemost,
    )
