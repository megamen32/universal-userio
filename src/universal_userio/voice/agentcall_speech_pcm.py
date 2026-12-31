"""Selected speech WAV decode and PCM readiness; no provider or path access."""
import audioop
import io
import wave
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator,
    native_speech_wav_decode_for, native_speech_pcm_quality_for, native_speech_pcm_resample_for,
)


def decode_speech_wav(content):
    evaluate = configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        with wave.open(io.BytesIO(content), "rb") as wav:
            channels, width, rate = wav.getnchannels(), wav.getsampwidth(), wav.getframerate()
            pcm = wav.readframes(wav.getnframes())
        if width != 2:
            pcm = audioop.lin2lin(pcm, width, 2)
        if channels == 2:
            pcm = audioop.tomono(pcm, 2, 0.5, 0.5)
        elif channels != 1:
            raise ValueError(f"unsupported WAV channel count: {channels}")
        return pcm, rate
    decode = native_speech_wav_decode_for(evaluate)
    if decode is None:
        raise CoreBindingError()
    raw = content if isinstance(content, bytes) else bytes(memoryview(content))
    result = decode(raw)
    if (type(result) is not tuple or len(result) != 2
            or type(result[0]) is not bytes or type(result[1]) is not int
            or not 1 <= result[1] <= 192000):
        raise CoreBindingError()
    return result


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


def resample_speech_pcm(pcm, source, target, state):
    evaluate = configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        return audioop.ratecv(pcm, 2, 1, source, target, state)
    resample = native_speech_pcm_resample_for(evaluate)
    if resample is None:
        raise CoreBindingError()
    result = resample(bytes(memoryview(pcm)), source, target, state)
    if (type(result) is not tuple or len(result) != 2
            or type(result[0]) is not bytes or len(result[0]) % 2):
        raise CoreBindingError()
    phase_pair = result[1]
    if (type(phase_pair) is not tuple or len(phase_pair) != 2
            or type(phase_pair[0]) is not int or not -(2**31) <= phase_pair[0] < 0
            or type(phase_pair[1]) is not tuple or len(phase_pair[1]) != 1):
        raise CoreBindingError()
    samples = phase_pair[1][0]
    if (type(samples) is not tuple or len(samples) != 2
            or any(type(sample) is not int or not -(2**31) <= sample < 2**31 for sample in samples)):
        raise CoreBindingError()
    return result
