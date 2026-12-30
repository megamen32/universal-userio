"""Pure decision: is a Telemost recorder explicitly configured?

Shared by the meeting command selection and the runtime voice plan so the
two cannot disagree. No voice extras are imported here.
"""
from __future__ import annotations

from collections.abc import Mapping

APPROVED_SSH_HOSTS = frozenset({'192.168.2.5', '192.168.2.75'})


def recorder_mode(environment: Mapping[str, str]) -> str | None:
    """'local', 'ssh' or None (not configured)."""
    if environment.get('USERIO_TELEMOST_LOCAL') == '1':
        return 'local'
    if environment.get('USERIO_TELEMOST_SSH_HOST', '') in APPROVED_SSH_HOSTS:
        return 'ssh'
    return None
