"""Selected dispatch of an already admitted private voice control line."""
import json
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_control_request_for,
)

_ROUTES=frozenset(("question","matrix_transport","matrix_answer_transport",
                   "telegram_transport","prepare_incoming","prepare"))


def decode_control_request(line):
    evaluate=configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        request=json.loads(line.decode())
        action=request.get("action")
        if action in {"question_call","question_call_probe"}:
            route="question"
        elif action in {"matrix_transport","matrix_answer_transport","telegram_transport","prepare_incoming"}:
            route=action
        else:
            route="prepare"
        return route,request
    decode=native_voice_control_request_for(evaluate)
    if decode is None:
        raise CoreBindingError()
    result=decode(line)
    if (type(result) is not tuple or len(result)!=2 or type(result[0]) is not str
            or result[0] not in _ROUTES or type(result[1]) is not dict):
        raise CoreBindingError()
    return result
