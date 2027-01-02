"""Selected readback of the exact existing durable admitted question row."""
import json
from .question_call_core import (
    PROTOCOL, TERMINAL, Intent, _EVENT, call_id_for, digest, readback_view,
)
from .rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_question_readback_for,
)


def readback_facts(row, *, owned):
    actor, choices, valid = '', [], False
    try:
        data = json.loads(row['intent'])
        intent = Intent(**{**data, 'choices': tuple(tuple(c) for c in data['choices'])})
        valid = (intent.request_id == row['request_id'] and intent.attempt_id == row['attempt_id']
                 and intent.store_generation == row['store_generation'] and intent.not_after == row['not_after']
                 and digest(intent) == row['digest'] and call_id_for(intent) == row['call_id'])
        if valid:
            actor, choices = intent.actor, [list(c) for c in intent.choices]
    except (ValueError, KeyError, TypeError, AttributeError):
        pass
    return {**{key: row[key] for key in ('attempt_id', 'request_id', 'call_id', 'status',
                                        'not_after', 'reason', 'receipt')},
            'owned': owned, 'actor': actor, 'choices': choices, 'intent_valid': valid}


def _valid_terminal_receipt(facts, receipt):
    state = facts['status']
    expected = {'protocol': PROTOCOL, 'event': _EVENT[state], 'callId': facts['call_id'],
                'call_id': facts['call_id'], 'request_id': facts['request_id'],
                'attempt_id': facts['attempt_id'], 'actor': facts['actor'], 'state': state}
    if not isinstance(receipt, dict):
        return False
    if state == 'confirmed':
        if (receipt.get('value') not in [c[0] for c in facts['choices']]
                or receipt.get('method') not in ('dtmf', 'speech')
                or receipt.get('input_method') != receipt.get('method')
                or any(receipt.get(key) is not True for key in ('readback', 'confirmed', 'confirmation'))):
            return False
        expected.update(value=receipt['value'], method=receipt['method'], input_method=receipt['method'],
                        readback=True, confirmed=True, confirmation=True)
    return receipt == expected


def legacy_question_readback(facts):
    state, reason, receipt = facts['status'], facts['reason'], None
    if not facts['intent_valid']:
        state, reason = 'unknown', 'question_intent_mismatch'
    elif state in TERMINAL:
        try:
            candidate = json.loads(facts['receipt']) if facts['receipt'] else None
        except (ValueError, TypeError):
            candidate = None
        if _valid_terminal_receipt(facts, candidate):
            receipt = facts['receipt']
        else:
            state, reason = 'unknown', 'terminal_receipt_invalid'
    elif state not in ('admitted', 'dialling', 'in_call'):
        state, reason = 'unknown', 'question_state_invalid'
    elif facts['receipt']:
        state, reason = 'unknown', 'terminal_receipt_invalid'
    return readback_view({**facts, 'status': state, 'reason': reason, 'receipt': receipt},
                         owned=facts['owned'])


def select_question_readback():
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return lambda row, *, owned: legacy_question_readback(readback_facts(row, owned=owned))
    native = native_voice_question_readback_for(evaluate)
    if native is None:
        raise CoreBindingError()

    def project(row, *, owned):
        facts = readback_facts(row, owned=owned)
        result = json.loads(native(json.dumps(facts, ensure_ascii=False, allow_nan=False)))
        if not isinstance(result, dict) or result.get('protocol') != PROTOCOL or any(
                result.get(key) != facts[key] for key in ('attempt_id', 'request_id', 'call_id', 'not_after')):
            raise CoreBindingError()
        return result

    return project
