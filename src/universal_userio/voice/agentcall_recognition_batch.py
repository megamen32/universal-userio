"""Selected actual caller turn composition; queue and terminal custody stay with handle_call."""
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_recognition_batch_for,
)


def recognition_batch(texts):
    evaluate = configured_read_evaluator()
    if evaluate is None:
        text = '\n'.join(texts)
        origins = [item.ended_at for item in texts if getattr(item, 'ended_at', None) is not None]
        oldest = [item.oldest_at for item in texts if getattr(item, 'oldest_at', None) is not None]
        ended_at = max(origins) if origins else None
        oldest_at = min(oldest) if oldest else (min(origins) if origins else None)
        stt_seconds = sum(getattr(item, 'stt_seconds', 0) for item in texts)
        rough = any(getattr(item, 'rough', False) for item in texts)
    else:
        native = native_voice_recognition_batch_for(evaluate)
        if native is None:
            raise CoreBindingError()
        text, ended_at, oldest_at, stt_seconds, rough = native([
            (item, getattr(item, 'ended_at', None), getattr(item, 'oldest_at', None),
             getattr(item, 'stt_seconds', 0), bool(getattr(item, 'rough', False)))
            for item in texts
        ])
    return text, {'ended_at': ended_at, 'oldest_at': oldest_at, 'stt_seconds': stt_seconds}, rough
