"""Read and save the owner-managed incoming caller-to-Dot map.

The running AgentCall gateway reads this same private file on every call, so
saving a valid map takes effect without recompiling or restarting anything.
"""
from __future__ import annotations

import os
import tempfile
from pathlib import Path

from .agentcall_dot import (
    PHONE_DOT_ERROR,
    dots,
    parse_phone_dot_map,
    phone_dot,
    resolve_named_phone_dot,
    valid_phone_dot_caller,
)

UNCONFIGURED = "phone_dot_map_unconfigured"
UNAVAILABLE = "phone_dot_map_unavailable"
INVALID = "phone_dot_routes_invalid"


class PhoneDotRouteError(ValueError):
    """Safe configuration error returned to the authorized form."""


def _path() -> Path | None:
    value = os.environ.get("AGENTCALL_PHONE_DOT_MAP", "").strip()
    return Path(value) if value else None


def _registered() -> tuple[list, object | None]:
    return dots(), phone_dot()


def _validated_entries(entries: object) -> list[tuple[str, str]]:
    if not isinstance(entries, list):
        raise PhoneDotRouteError(INVALID)
    registered, primary = _registered()
    validated: list[tuple[str, str]] = []
    callers: set[str] = set()
    names: set[str] = set()
    for entry in entries:
        if not isinstance(entry, dict) or set(entry) != {"caller", "dot"}:
            raise PhoneDotRouteError(INVALID)
        caller, name = entry["caller"], entry["dot"]
        if (not isinstance(caller, str) or not isinstance(name, str)
                or not valid_phone_dot_caller(caller) or name == "on"
                or caller in callers or name in names):
            raise PhoneDotRouteError(INVALID)
        try:
            resolve_named_phone_dot(name, registered, primary)
        except ValueError:
            raise PhoneDotRouteError(INVALID) from None
        callers.add(caller)
        names.add(name)
        validated.append((caller, name))
    return validated


def _snapshot(routes: list[tuple[str, str]]) -> dict[str, object]:
    registered, primary = _registered()
    path = _path()
    return {
        "configured": path is not None,
        "routes": [{"caller": caller, "dot": name} for caller, name in routes],
        "registered_dots": [item.name for item in registered],
        "primary_dot": primary.name if primary is not None else None,
    }


def load_phone_dot_routes() -> dict[str, object]:
    """Return the current private map, refusing an invalid active file."""
    path = _path()
    if path is None:
        return _snapshot([])
    try:
        text = path.read_text(encoding="utf-8") if path.exists() else ""
    except (OSError, UnicodeError):
        raise PhoneDotRouteError(UNAVAILABLE) from None
    try:
        parsed = parse_phone_dot_map(text)
    except ValueError:
        raise PhoneDotRouteError(UNAVAILABLE) from None
    registered, primary = _registered()
    for name in parsed.values():
        try:
            resolve_named_phone_dot(name, registered, primary)
        except ValueError:
            raise PhoneDotRouteError(UNAVAILABLE) from None
    return _snapshot(list(parsed.items()))


def save_phone_dot_routes(entries: object) -> dict[str, object]:
    """Validate the complete map before replacing the existing private file."""
    path = _path()
    if path is None:
        raise PhoneDotRouteError(UNCONFIGURED)
    validated = _validated_entries(entries)
    content = "".join(f"{caller} {name}\n" for caller, name in validated)
    try:
        current = path.read_text(encoding="utf-8") if path.exists() else None
    except (OSError, UnicodeError):
        raise PhoneDotRouteError(UNAVAILABLE) from None
    if current != content:
        temporary = ""
        try:
            descriptor, temporary = tempfile.mkstemp(
                prefix=".phone-dot-map.", dir=str(path.parent))
            os.fchmod(descriptor, 0o600)
            with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
                handle.write(content)
                handle.flush()
                os.fsync(handle.fileno())
            os.replace(temporary, path)
            temporary = ""
        except OSError:
            if temporary:
                try:
                    os.unlink(temporary)
                except OSError:
                    pass
            raise PhoneDotRouteError(UNAVAILABLE) from None
    return load_phone_dot_routes()


__all__ = [
    "INVALID",
    "PHONE_DOT_ERROR",
    "PhoneDotRouteError",
    "UNAVAILABLE",
    "UNCONFIGURED",
    "load_phone_dot_routes",
    "save_phone_dot_routes",
]
