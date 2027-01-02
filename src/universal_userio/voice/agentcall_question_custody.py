"""Selected existing admitted question call attachment custody, no dial authority."""
from collections import deque
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_question_custody_for,
)


class LegacyQuestionCustody:
    def __init__(self):
        self.pending = {}
        self.finished = deque(maxlen=256)
        self.next_token = 0

    def expects(self, call_id):
        return call_id in self.pending or call_id in self.finished

    def reserve(self, call_id):
        if self.expects(call_id):
            return None
        self.next_token += 1
        self.pending[call_id] = (self.next_token, False)
        return self.next_token

    def claim_attachment(self, call_id, token):
        if self.pending.get(call_id) != (token, False):
            return False
        self.pending[call_id] = (token, True)
        return True

    def finish(self, call_id, token):
        row = self.pending.get(call_id)
        if row is None or row[0] != token:
            return False
        self.pending.pop(call_id)
        self.finished.append(call_id)
        return True


def create_question_custody():
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return LegacyQuestionCustody()
    native = native_voice_question_custody_for(evaluate)
    if native is None:
        raise CoreBindingError()
    return native()
