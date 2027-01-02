"""Selected existing bidirectional voice worker pipe gate; no new authority."""
import json
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_transport_frame_for,
)


def _legacy_frame(mode,line):
    capacities={"matrix_control":"Matrix control exceeds limit",
                "matrix_event":"Matrix transport event exceeds limit",
                "telegram_control":"Telegram input exceeds limit",
                "telegram_event":"Telegram event exceeds limit"}
    if len(line)>65536:raise ValueError(capacities[mode])
    frame=json.loads(line)
    if mode=="matrix_control" and frame.get("type")!="matrix_crypto_result":
        raise ValueError("unsupported Matrix control frame")
    if mode=="telegram_control" and frame.get("type") not in {"rpc_result","telegram_update","hangup"}:
        raise ValueError("unsupported Telegram control frame")


def transport_frame_gate():
    evaluate=configured_read_evaluator()
    if evaluate is None:return _legacy_frame
    validate=native_voice_transport_frame_for(evaluate)
    if validate is None:raise CoreBindingError()
    def gate(mode,line):
        if validate(mode,line) is not True:raise ValueError("invalid native voice transport frame")
    return gate
