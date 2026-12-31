"""Selected chunk admission; original archive reader and provider stay outside."""
import audioop
import math
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_transcription_cursor_for,
    native_voice_digital_silence_for,
)

CHUNK_SECONDS=60
JOB_SECONDS=1100


def _legacy_silence(pcm):
    return not pcm or audioop.max(audioop.bias(pcm,2,-audioop.avg(pcm,2)),2)<=1


def digital_silence(pcm):
    evaluate=configured_read_evaluator()
    if evaluate is None:return _legacy_silence(pcm)
    predicate=native_voice_digital_silence_for(evaluate)
    if predicate is None:raise CoreBindingError()
    result=predicate(bytes(pcm))
    if type(result) is not bool:raise CoreBindingError()
    return result


class LegacyTranscriptionCursor:
    def __init__(self,rate):
        if rate not in (8000,12000,16000,24000,32000,44100,48000):
            raise ValueError("invalid transcription rate")
        self.rate=rate
        self.position=0

    def next(self,pcm,elapsed):
        if not math.isfinite(elapsed) or elapsed<0:raise ValueError("invalid transcription elapsed time")
        if elapsed>JOB_SECONDS:raise TimeoutError("transcription deadline")
        if not pcm or len(pcm)%2:raise ValueError("invalid transcription chunk")
        frames=len(pcm)//2
        if frames>CHUNK_SECONDS*self.rate or self.position+frames>2*3600*self.rate:
            raise ValueError("transcription chunk or track exceeds bound")
        result=(self.position/self.rate,frames/self.rate,not _legacy_silence(pcm))
        self.position+=frames
        return result


def create_transcription_cursor(rate):
    evaluate=configured_read_evaluator()
    if evaluate is None:return LegacyTranscriptionCursor(rate)
    factory=native_voice_transcription_cursor_for(evaluate)
    if factory is None:raise CoreBindingError()
    return factory(rate)
