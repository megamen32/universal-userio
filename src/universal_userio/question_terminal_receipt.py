"""Selected terminal result of the original admitted phone question."""
import json
from .question_call_core import PROTOCOL, receipt_for
from .rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_question_receipt_for,
)


def select_question_receipt():
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return receipt_for
    native = native_voice_question_receipt_for(evaluate)
    if native is None:
        raise CoreBindingError()

    def build(intent, call_id, state, talk=None):
        evidence = None if talk is None else (
            talk.phase, talk.outcome, talk.value, talk.label, talk.method)
        result = json.loads(native(intent.request_id, intent.attempt_id, call_id,
                                   intent.actor, state, list(intent.choices), evidence))
        expected = {'protocol': PROTOCOL, 'request_id': intent.request_id,
                    'attempt_id': intent.attempt_id, 'callId': call_id, 'call_id': call_id,
                    'actor': intent.actor, 'state': state}
        if not isinstance(result, dict) or any(result.get(key) != value for key, value in expected.items()):
            raise CoreBindingError()
        if state == 'confirmed':
            if (talk is None or result.get('value') != talk.value or result.get('method') != talk.method
                    or result.get('input_method') != talk.method or result.get('event') != 'question_answer'
                    or any(result.get(key) is not True for key in ('readback', 'confirmed', 'confirmation'))):
                raise CoreBindingError()
        elif any(key in result for key in ('value', 'input_method', 'method', 'readback', 'confirmed', 'confirmation')):
            raise CoreBindingError()
        return result

    return build
