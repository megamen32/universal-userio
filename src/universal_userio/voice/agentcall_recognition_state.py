"""Selected serial recognition state; existing host retains provider/evidence effects."""
import math
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_recognition_state_for,
)


class _LegacyRecognitionState:
    def __init__(self):
        self.clear()
        self.utterance=self.evidence=0

    def clear(self):
        self.carry=b""
        self.ended=self.oldest=None
        self.seconds=0.0

    def separate(self,at,size):
        if self.carry and at is not None and self.ended is not None and at-self.ended-size/16000>1.5:
            previous=self.carry
            self.clear()
            return previous
        return None

    def append(self,pcm,at):
        self.carry+=pcm
        if at is not None:
            self.ended=at if self.ended is None else max(self.ended,at)
            self.oldest=at if self.oldest is None else min(self.oldest,at)
        return self.carry

    def snapshot(self):
        return self.carry

    def elapsed(self,seconds):
        self.seconds+=seconds

    def saturated(self):
        return len(self.carry)>640000

    def next_utterance(self):
        self.utterance+=1
        return self.utterance

    def take_recognized(self):
        result=self.ended,self.seconds,self.oldest
        self.clear()
        return result

    def next_evidence(self):
        number=self.evidence
        self.evidence+=1
        return number


class _NativeRecognitionState:
    def __init__(self,native):
        self.native=native

    @staticmethod
    def _bytes(value):
        if type(value) is not bytes:
            raise CoreBindingError()
        return value

    def clear(self):
        self.native.clear()

    def separate(self,at,size):
        value=self.native.separate(at,size)
        return None if value is None else self._bytes(value)

    def append(self,pcm,at):
        return self._bytes(self.native.append(bytes(pcm),at))

    def snapshot(self):
        return self._bytes(self.native.snapshot())

    def elapsed(self,seconds):
        self.native.elapsed(seconds)

    def saturated(self):
        value=self.native.saturated()
        if type(value) is not bool:
            raise CoreBindingError()
        return value

    def next_utterance(self):
        value=self.native.next_utterance()
        if type(value) is not int or value<1:
            raise CoreBindingError()
        return value

    def take_recognized(self):
        value=self.native.take_recognized()
        if (type(value) is not tuple or len(value)!=3
                or type(value[1]) is not float or not math.isfinite(value[1]) or value[1]<0
                or any(item is not None and (type(item) not in (int,float) or not math.isfinite(item))
                       for item in (value[0],value[2]))):
            raise CoreBindingError()
        return value

    def next_evidence(self):
        value=self.native.next_evidence()
        if type(value) is not int or value<0:
            raise CoreBindingError()
        return value


def create_recognition_state():
    evaluate=configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        return _LegacyRecognitionState()
    factory=native_voice_recognition_state_for(evaluate)
    if factory is None:
        raise CoreBindingError()
    return _NativeRecognitionState(factory())
