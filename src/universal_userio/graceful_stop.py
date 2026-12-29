"""Turn SIGTERM/SIGINT into a prompt, clean stop of one UserIO process.

A rollout gives the whole backend a few seconds. Workers must not sit out a
long provider read, and the core must finish (or durably leave as "sending")
an outgoing send that is already running instead of dying mid-request.
"""
from __future__ import annotations

import contextlib
import signal
import threading
from collections.abc import Callable, Iterator


class Stopped(BaseException):
    """Raised inside an interruptible section when a stop signal arrives."""


def install_stop_signals(
    stop: threading.Event, on_stop: Callable[[], None] | None = None,
) -> Callable[[], contextlib.AbstractContextManager[None]]:
    """Set `stop` on SIGTERM/SIGINT and return an `interruptible()` section.

    Outside the section a signal only sets `stop`; the loop ends at its next
    check. Inside it the signal also raises Stopped, which aborts a blocking
    read. Use the section only for work that is safe to abandon: reads, and
    deliveries the receiver deduplicates.
    """
    depth = [0]

    def handle(_signum, _frame) -> None:
        first = not stop.is_set()
        stop.set()
        if first and on_stop is not None:
            on_stop()
        if depth[0]:
            raise Stopped()

    for signum in (signal.SIGTERM, signal.SIGINT):
        signal.signal(signum, handle)

    @contextlib.contextmanager
    def interruptible() -> Iterator[None]:
        if stop.is_set():
            raise Stopped()
        depth[0] += 1
        try:
            yield
        finally:
            depth[0] -= 1

    return interruptible


class InFlight:
    """Count running requests so shutdown can wait for them, bounded."""

    def __init__(self) -> None:
        self._count = 0
        self._changed = threading.Condition()

    @contextlib.contextmanager
    def track(self) -> Iterator[None]:
        with self._changed:
            self._count += 1
        try:
            yield
        finally:
            with self._changed:
                self._count -= 1
                self._changed.notify_all()

    def drain(self, timeout: float) -> int:
        """Wait up to `timeout` seconds; return how many are still running."""
        with self._changed:
            self._changed.wait_for(lambda: self._count == 0, timeout=max(0.0, timeout))
            return self._count
