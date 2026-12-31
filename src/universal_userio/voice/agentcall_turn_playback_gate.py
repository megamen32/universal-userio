"""Per-call VAD/STT gate; asyncio notifications stay at the effect boundary."""
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_turn_playback_gate_for,
)


class LegacyTurnPlaybackState:
    def __init__(self):
        self.pending=0
        self.stopped=False

    def begin(self):
        self.pending+=1

    def finish(self):
        self.pending=max(0,self.pending-1)

    def set_stop(self):
        self.stopped=True

    def clear_stop(self):
        self.stopped=False


def create_turn_playback_gate():
    evaluate=configured_read_evaluator()
    if evaluate is None:
        return LegacyTurnPlaybackState()
    factory=native_voice_turn_playback_gate_for(evaluate)
    if factory is None:
        raise CoreBindingError()
    return factory()
