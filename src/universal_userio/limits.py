"""Owner-configurable media and extraction limits."""
import json
from dataclasses import dataclass
from typing import Mapping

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


def limits_from_sources(env: Mapping[str, str], saved: Mapping[str, object] | None = None) -> Limits:
    saved = saved or {}
    defaults = Limits()
    names = {
        "mcp_file_bytes": "MAX_MCP_FILE_BYTES", "stt_response_bytes": "USERIO_STT_MAX_RESPONSE_BYTES",
        "ocr_max_input_bytes": "USERIO_OCR_MAX_INPUT_BYTES", "ocr_max_dimension": "USERIO_OCR_MAX_DIMENSION",
        "ocr_max_alloc_bytes": "USERIO_OCR_MAX_ALLOC_BYTES", "ocr_output_chars": "USERIO_OCR_MAX_OUTPUT_CHARS",
        "stt_deadline_seconds": "USERIO_STT_DEADLINE_SECONDS", "embedding_deadline_seconds": "USERIO_EMBEDDING_DEADLINE_SECONDS",
    }
    values = {}
    for field, env_name in names.items():
        raw = saved.get(field, env.get(env_name, getattr(defaults, field)))
        try: value = int(raw)
        except (TypeError, ValueError): value = getattr(defaults, field)
        values[field] = value if value > 0 else getattr(defaults, field)
    return Limits(**values)
