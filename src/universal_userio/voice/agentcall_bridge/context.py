"""Sanitized call context and opaque peer identity."""

from __future__ import annotations

from typing import Any
from typing import Mapping
import hashlib
import re



AGENT_CONTEXT_LIMITS = {
    "voice_transport": 16,
    "voice_target": 256,
    "voice_receipt_id": 256,
    "voice_account_ref": 256,
    "voice_room": 256,
    "voice_sdk_user_id": 36,
    "voice_recipient_proof": 4096,
    "secretary_voice_call_id": 36,
    "call_mode": 16,
    "qa_caller": 256,
    "qa_room": 256,
    "qa_account_ref": 256,
    "qa_sdk_user_id": 36,
    "incident_id": 128,
    "event_type": 128,
    "severity": 32,
    "title": 512,
    "body": 1200,
    "session_id": 256,
    "session_harness": 32,
    "source_id": 128,
    "host_id": 128,
    "signal_type": 64,
    "correlation_id": 256,
}
ALLOWED_AGENT_HARNESSES = {"codex", "hermes", "opencode", "zcode", "claude", "qoder", "fast-agent", "chatgpt"}

def normalized_peer_digits(value: str) -> str:
    digits = re.sub(r"\D", "", value)
    return '7' + digits[1:] if len(digits) == 11 and digits.startswith('8') else digits


def call_peer_snapshot(account_ref: str, actual_peer: str) -> tuple[str, str]:
    """Opaque v1 identity; raw numbers stay in private call preparation only."""
    account_ref = account_ref.strip()
    digits = normalized_peer_digits(actual_peer)
    if not account_ref or not re.fullmatch(r'[1-9][0-9]{7,14}', digits):
        return '', ''
    digest = hashlib.sha256((account_ref + '\0' + digits).encode('utf-8')).hexdigest()
    return account_ref, 'phone:v1:' + digest

def sanitize_agent_context(value: Any) -> dict[str, str]:
    if not isinstance(value, Mapping):
        return {}
    context = {
        key: " ".join(str(value.get(key) or "").split())[:limit]
        for key, limit in AGENT_CONTEXT_LIMITS.items()
    }
    context["session_harness"] = context["session_harness"].lower()
    if (
        not context["session_id"]
        or context["session_harness"] not in ALLOWED_AGENT_HARNESSES
    ):
        context["session_id"] = ""
        context["session_harness"] = ""
    return context
