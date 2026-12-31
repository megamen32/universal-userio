"""Selected preparation of already decoded PCM; no provider or path access."""
import audioop
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator,
    native_speech_pcm_convert_for, native_speech_pcm_quality_for,
)


def convert_speech_pcm(pcm, width, channels):
    evaluate = configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        if width != 2:
            pcm = audioop.lin2lin(pcm, width, 2)
        if channels == 2:
            pcm = audioop.tomono(pcm, 2, 0.5, 0.5)
        elif channels != 1:
            raise ValueError(f"unsupported WAV channel count: {channels}")
        return pcm
    convert = native_speech_pcm_convert_for(evaluate)
    if convert is None:
        raise CoreBindingError()
    converted = convert(pcm, width, channels)
    if type(converted) is not bytes:
        raise CoreBindingError()
    return converted


def speech_pcm_quality(native_len, checked, text_len):
    evaluate = configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        floor = max(3200, min(60000, text_len * 450)) if text_len else 30000
        if len(checked) < floor:
            return 1, floor
        if native_len % 2 or audioop.rms(checked, 2) < 50 or audioop.max(checked, 2) < 200:
            return 2, floor
        if len(checked) > 960000:
            return 3, floor
        return 0, floor
    quality = native_speech_pcm_quality_for(evaluate)
    if quality is None:
        raise CoreBindingError()
    result = quality(native_len, bytes(checked), text_len)
    if (type(result) is not tuple or len(result) != 2
            or type(result[0]) is not int or result[0] not in range(4)
            or type(result[1]) is not int or not 3200 <= result[1] <= 60000):
        raise CoreBindingError()
    return result
