"""Selected existing engine startup plan after the original consumed-call policy."""
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_engine_plan_for,
)


def legacy_engine_plan(mode, prepared, guest, qa, incoming, context, session,
                       fast_enabled, answer_gate, matrix, secretary):
    prompt = ('guest' if guest else 'qa' if qa else
              ('incoming_context' if incoming else 'outgoing_context')
              if prepared and context else 'default')
    fast = prepared and not guest and not qa and (session or mode in ('incoming', 'owner') and fast_enabled)
    access = fast and mode in ('incoming', 'owner')
    return (prompt, mode == 'incoming' and not fast_enabled, fast, access,
            access and not answer_gate and not matrix, prepared and not guest and secretary)


def resolve_engine_plan(mode, prepared, guest, qa, incoming, context, session,
                        fast_enabled, answer_gate, matrix, secretary):
    args = (mode, prepared, guest, qa, incoming, context, session,
            fast_enabled, answer_gate, matrix, secretary)
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return legacy_engine_plan(*args)
    native = native_voice_engine_plan_for(evaluate)
    if native is None:
        raise CoreBindingError()
    plan = native(*args)
    if (type(plan) is not tuple or len(plan) != 6
            or plan[0] not in ('default','guest','qa','incoming_context','outgoing_context')
            or any(type(value) is not bool for value in plan[1:])):
        raise CoreBindingError()
    # Existing caller authority is the ceiling, never a result from a provider.
    prompt, facts, fast, access, keypad, use_secretary = plan
    if ((guest and (prompt != 'guest' or facts or fast or access or keypad or use_secretary))
            or (qa and prompt != 'qa')
            or facts and (mode != 'incoming' or fast_enabled)
            or ((not prepared or qa) and (fast or access or keypad))
            or fast and not (session or mode in ('incoming', 'owner') and fast_enabled)
            or access and (not fast or mode not in ('incoming','owner'))
            or keypad and (not access or answer_gate or matrix)
            or use_secretary and (not prepared or not secretary)):
        raise CoreBindingError()
    return plan
