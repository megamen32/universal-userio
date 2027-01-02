"""Selected existing adaptive speech coalescing state and target."""
import math
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_speech_chunk_budget_for,
)


class LegacySpeechChunkBudget:
    def __init__(self):
        self.characters=0
        self.duration=0.0
        self.render_seconds=0.0
        self.observed=False

    def observe(self,characters,duration,render_seconds):
        self.characters+=characters
        self.duration+=duration
        self.render_seconds=render_seconds
        self.observed=True

    def may_coalesce(self,progress):
        return self.observed and not progress

    def target_chars(self,coverage_seconds):
        rate=self.characters/max(.001,self.duration)
        return min(480,max(20,math.ceil(max(self.render_seconds,coverage_seconds)*rate)))

    def can_merge(self,current,following,progress):
        return not progress and current+1+following<=480


def create_speech_chunk_budget():
    evaluate=configured_read_evaluator()
    if evaluate is None:return LegacySpeechChunkBudget()
    factory=native_voice_speech_chunk_budget_for(evaluate)
    if factory is None:raise CoreBindingError()
    return factory()
