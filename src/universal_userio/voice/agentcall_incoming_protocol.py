"""Decode only a line already read by the dedicated incoming callback.

No socket, peer or owner admission is created by this helper.
"""
import json

from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_incoming_caller_for,
)


def decode_incoming_caller(line):
    evaluate = configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        request = json.loads(line.decode())
        if request.get("action") != "prepare_incoming":
            raise ValueError("The incoming socket only prepares incoming calls")
        return str(request.get("caller_number") or "")
    decode = native_voice_incoming_caller_for(evaluate)
    if decode is None:
        raise CoreBindingError()
    caller = decode(line)
    if type(caller) is not str:
        raise CoreBindingError()
    return caller
