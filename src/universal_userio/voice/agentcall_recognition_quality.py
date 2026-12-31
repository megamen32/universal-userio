"""Selected live recognition quality; no provider, evidence or interrupt effects."""
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_recognition_quality_for,
)
from universal_userio.voice.agentcall_call_quality import audio_measure, is_speech_for_us


def recognition_quality(text, pcm):
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return is_speech_for_us(text, audio_measure(pcm))
    native = native_voice_recognition_quality_for(evaluate)
    if native is None:
        raise CoreBindingError()
    return native(text, pcm)
