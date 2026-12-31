"""Selected v1 request parser against the existing configured question route."""
from dataclasses import asdict
import json
import math
from .question_call_core import Intent, Refused, parse_intent
from .rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_question_admission_for,
)


def selected_question_admission(payload, config):
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return parse_intent(payload, config)
    native = native_voice_question_admission_for(evaluate)
    if native is None:
        raise CoreBindingError()
    # JSON's non-finite numeric extension cannot be represented in Rust's
    # standard JSON. An invalid deadline stays invalid, with its normal
    # validation order (after route binding).
    if isinstance(payload, dict) and type(payload.get('not_after')) is float and not math.isfinite(payload['not_after']):
        payload = {**payload, 'not_after': None}
    try:
        raw = json.dumps(payload, ensure_ascii=True, allow_nan=False)
    except (TypeError, ValueError):
        raise Refused('invalid question request') from None
    response = json.loads(native(raw, json.dumps(asdict(config), ensure_ascii=True)))
    if not isinstance(response, dict):
        raise CoreBindingError()
    if response.get('ok') is False:
        if response.get('kind') == 'permission':
            raise PermissionError(response.get('reason'))
        if response.get('kind') == 'refused':
            raise Refused(response.get('reason'))
        raise CoreBindingError()
    if response.get('ok') is not True:
        raise CoreBindingError()
    data = response.get('intent')
    if not isinstance(data, dict) or any(data.get(key) != getattr(config, key)
            for key in ('actor', 'account_ref', 'target_ref', 'store_generation')):
        raise CoreBindingError()
    return Intent(**{**data, 'choices': tuple(tuple(c) for c in data['choices'])})
