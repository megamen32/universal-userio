"""Selected call-close state; recorder and original manifest effects stay outside."""
from universal_userio.rust_core_binding import (
    CoreBindingError,configured_read_evaluator,native_voice_recording_close_for,
)


class LegacyRecordingClose:
    def __init__(self):
        self.phase="open"
        self.reported=False

    def report_failure(self,present):
        if not present or self.reported:return False
        self.reported=True
        return True

    def begin_finalize(self):
        if self.phase!="open":return False
        self.phase="finalizing"
        return True

    def finish_manifest(self,present):
        if self.phase=="finalizing":
            self.phase="manifest" if present else "terminal"

    def begin_submission(self):
        if self.phase!="manifest":return False
        self.phase="submitting"
        return True

    def observe_receipt(self,status):
        if self.phase!="submitting":return False
        self.phase="terminal"
        return status in {"QUEUED","PROCESSING","COMPLETE","INCOMPLETE"}


def create_recording_close():
    evaluate=configured_read_evaluator()
    if evaluate is None:return LegacyRecordingClose()
    factory=native_voice_recording_close_for(evaluate)
    if factory is None:raise CoreBindingError()
    return factory()
