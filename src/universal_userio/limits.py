"""Owner-configurable media and extraction limits."""
import json
from dataclasses import dataclass
from typing import Mapping

from .rust_core_binding import CoreBindingError, evaluate_result

MiB = 1024 * 1024

@dataclass(frozen=True, slots=True)
class Limits:
    mcp_file_bytes: int = 256 * MiB
    stt_response_bytes: int = 64 * MiB
    ocr_max_input_bytes: int = 64 * MiB
    ocr_max_dimension: int = 16384
    ocr_max_alloc_bytes: int = 1024 * MiB
    ocr_output_chars: int = 64000
    stt_deadline_seconds: int = 120
    embedding_deadline_seconds: int = 180

def decode_saved_limits(raw: object) -> dict[str, object]:
    """Read persisted limits, including legacy repeatedly JSON-encoded objects."""
    while isinstance(raw, str) and raw:
        try:
            raw = json.loads(raw)
        except (ValueError, RecursionError):
            return {}
    return raw if isinstance(raw, dict) else {}


_NAMES = {
    "mcp_file_bytes": "MAX_MCP_FILE_BYTES", "stt_response_bytes": "USERIO_STT_MAX_RESPONSE_BYTES",
    "ocr_max_input_bytes": "USERIO_OCR_MAX_INPUT_BYTES", "ocr_max_dimension": "USERIO_OCR_MAX_DIMENSION",
    "ocr_max_alloc_bytes": "USERIO_OCR_MAX_ALLOC_BYTES", "ocr_output_chars": "USERIO_OCR_MAX_OUTPUT_CHARS",
    "stt_deadline_seconds": "USERIO_STT_DEADLINE_SECONDS", "embedding_deadline_seconds": "USERIO_EMBEDDING_DEADLINE_SECONDS",
}


def _native_limits(evaluator, env, saved):
    errors = {}
    def lexeme(raw, source, field):
        try:
            # Preserve exact Python int coercion at the typed language boundary.
            # Hex avoids fixed integer or decimal-string transport limits.
            return hex(int(raw))
        except (TypeError, ValueError):
            return None
        except OverflowError as error:
            errors[(source,field)] = error
            return "overflow"

    # Only known numeric fields cross the boundary: never a full environment,
    # settings object, raw invalid input, or credential.
    payload = {
        "saved": {field:lexeme(saved[field],"saved",field) for field in _NAMES if field in saved},
        "environment": {field:lexeme(env[name],"environment",field)
                        for field,name in _NAMES.items() if name in env},
    }
    result = evaluate_result(evaluator, "limits.resolve", payload)
    if type(result) is not dict:
        raise CoreBindingError()
    if set(result) == {"overflow"}:
        marker = result["overflow"]
        if type(marker) is not dict or set(marker) != {"source","field"}:
            raise CoreBindingError()
        if type(marker["source"]) is not str or type(marker["field"]) is not str:
            raise CoreBindingError()
        field = marker["field"]
        if field not in _NAMES or marker["source"] != ("saved" if field in saved else "environment"):
            raise CoreBindingError()
        original = errors.get((marker["source"],field))
        if original is None:
            raise CoreBindingError()
        raise original
    if set(result) != {"limits"} or type(result["limits"]) is not dict or set(result["limits"]) != set(_NAMES):
        raise CoreBindingError()
    values = {}
    for field,wire in result["limits"].items():
        if type(wire) is not str:
            raise CoreBindingError()
        try:
            value = int(wire,16)
        except ValueError:
            raise CoreBindingError() from None
        if value <= 0 or hex(value) != wire:
            raise CoreBindingError()
        values[field] = value
    return Limits(**values)


def limits_from_sources(env: Mapping[str, str], saved: Mapping[str, object] | None = None,
                       *, evaluator=None) -> Limits:
    saved = saved or {}
    if evaluator is not None:
        return _native_limits(evaluator, env, saved)
    # REMOVE_AFTER 2027-02-21: retire the Python reference after native parity
    # and migration of the remaining MCP-file and voice consumers.
    defaults = Limits()
    values = {}
    for field, env_name in _NAMES.items():
        raw = saved.get(field, env.get(env_name, getattr(defaults, field)))
        try: value = int(raw)
        except (TypeError, ValueError): value = getattr(defaults, field)
        values[field] = value if value > 0 else getattr(defaults, field)
    return Limits(**values)
