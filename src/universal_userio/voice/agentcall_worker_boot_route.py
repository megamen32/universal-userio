"""Selected existing FastAgent worker boot identity; process effects stay in the host."""
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_worker_boot_route_for,
)


class LegacyWorkerBootRoute:
    def __init__(self):
        self._route = None

    def matches(self, signature):
        return self._route == signature

    def remember(self, signature):
        self._route = signature

    def clear(self):
        self._route = None


def create_worker_boot_route():
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return LegacyWorkerBootRoute()
    native = native_voice_worker_boot_route_for(evaluate)
    if native is None:
        raise CoreBindingError()
    return native()
