"""Selected existing audio queue accounting, no playback/model authority."""
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_turn_stream_state_for,
)


class LegacyVoiceTurnStreamState:
    def __init__(self,started):
        self.open=True
        self.started=started
        self.queued=0.
        self.current=0.
        self.playback_end=0.

    def add_audio(self,duration):
        self.queued+=duration

    def take_audio(self,duration):
        self.queued=max(0.,self.queued-duration)
        self.current=duration

    def playback_started(self,now,duration):
        self.current=0.
        self.playback_end=now+duration

    def playback_finished(self,now):
        self.playback_end=now

    def discard_current(self):
        self.current=0.

    def coverage(self,now):
        return max(0.,self.playback_end-now)+self.current+self.queued

    def quiet_due(self,now,silence,phrases_empty,audio_empty):
        return now-max(self.started,self.playback_end)>=silence and phrases_empty and audio_empty and not self.current and not self.queued

    def close(self):
        self.open=False


def create_turn_stream_state(started):
    evaluate=configured_read_evaluator()
    if evaluate is None:return LegacyVoiceTurnStreamState(started)
    factory=native_voice_turn_stream_state_for(evaluate)
    if factory is None:raise CoreBindingError()
    return factory(started)
