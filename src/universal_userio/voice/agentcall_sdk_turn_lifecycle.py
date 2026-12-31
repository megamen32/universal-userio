"""Selected existing persistent SDK worker lifecycle; no tool authority."""
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_sdk_turn_lifecycle_for,
)


class LegacySdkTurnLifecycle:
    def __init__(self):
        self.phase="boot"
        self.active=None
        self.admitted=set()

    @property
    def usable(self):return self.phase not in {"poisoned","closed"}

    def ready(self,event):
        if self.phase!="boot":return False
        self.phase="ready" if event=="ready" else "poisoned"
        return self.phase=="ready"

    def begin_turn(self,turn):
        if self.phase!="ready" or not turn or turn in self.admitted:return False
        self.admitted.add(turn);self.active=turn;self.phase="active"
        return True

    def settle(self,turn,event,response_turn):
        if self.phase!="active" or self.active!=turn:return False
        self.active=None
        self.phase="ready" if event=="result" and response_turn==turn else "poisoned"
        return self.phase=="ready"

    def fail_turn(self,turn):
        if self.phase=="active" and self.active==turn:
            self.active=None;self.phase="poisoned"

    def close(self):
        self.active=None;self.phase="closed"


def create_sdk_turn_lifecycle():
    evaluate=configured_read_evaluator()
    if evaluate is None:return LegacySdkTurnLifecycle()
    factory=native_voice_sdk_turn_lifecycle_for(evaluate)
    if factory is None:raise CoreBindingError()
    return factory()
