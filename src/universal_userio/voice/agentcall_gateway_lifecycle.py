"""Select the per-gateway lifecycle; private listener authority stays outside."""
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_gateway_lifecycle_for,
)


class LegacyVoiceGatewayLifecycle:
    """Explicit Python rollback of the original gateway counters."""
    def __init__(self):
        self.draining = False
        self.active_admissions = 0
        self.active_audio = 0

    def maintenance(self, action, prepared):
        if action == 'drain':
            self.draining = True
        elif action == 'open':
            self.draining = False
        elif action != 'status':
            raise ValueError('unsupported maintenance action')
        return (self.draining, self.active_admissions, self.active_audio, prepared,
                self.draining and not (self.active_admissions or self.active_audio or prepared))

    def begin_admission(self):
        if self.draining:
            return False
        self.active_admissions += 1
        return True

    def end_admission(self):
        self.active_admissions -= 1

    def begin_audio(self):
        self.active_audio += 1

    def end_audio(self):
        self.active_audio -= 1

    def allows_audio(self, prepared):
        return not self.draining or prepared


def create_voice_gateway_lifecycle():
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return LegacyVoiceGatewayLifecycle()
    factory = native_voice_gateway_lifecycle_for(evaluate)
    if factory is None:
        raise CoreBindingError()
    return factory()
