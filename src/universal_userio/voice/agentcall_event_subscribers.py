"""Selected existing private event subscriber lifecycle; socket custody stays with Python."""
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_event_subscribers_for,
)


class LegacyEventSubscribers:
    def __init__(self):
        self.next_token = 0
        self.tokens = set()

    def subscribe(self):
        self.next_token += 1
        self.tokens.add(self.next_token)
        return self.next_token

    def snapshot(self):
        return sorted(self.tokens)

    def retire(self, token):
        if token not in self.tokens:
            return False
        self.tokens.remove(token)
        return True


def create_event_subscribers():
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return LegacyEventSubscribers()
    native = native_voice_event_subscribers_for(evaluate)
    if native is None:
        raise CoreBindingError()
    return native()
