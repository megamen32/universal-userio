"""Selected existing lifecycle policy after consumption, never caller admission."""
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_session_policy_for,
)


def resolve_session_policy(mode, prepared, qa, host, matrix, provider, dot):
    evaluate=configured_read_evaluator()
    if evaluate is None:
        guest=mode in {"incoming_guest","qa_incoming"} and not qa
        incoming=mode in {"incoming","incoming_guest"} or qa
        host_answered=prepared and host and mode in {"incoming","incoming_guest"}
        return (guest,incoming,host_answered,host_answered and not guest,
                mode in {"incoming","owner"} and not provider and not qa and not matrix,
                host_answered and not qa and dot,host_answered and not provider)
    decode=native_voice_session_policy_for(evaluate)
    if decode is None:
        raise CoreBindingError()
    result=decode(mode,prepared,qa,host,matrix,provider,dot)
    if type(result) is not tuple or len(result)!=7 or any(type(value) is not bool for value in result):
        raise CoreBindingError()
    return result
