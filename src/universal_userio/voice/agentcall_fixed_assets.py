"""Stable process-local cache shared by the existing host producer and consumers."""
import json
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_fixed_speech_cache_for,
    native_speech_wait_manifest_for,
)


class ReadySpeechCache:
    def __init__(self):
        # The independent worker imports the same empty compatibility cache,
        # but only the existing host startup selects and populates an asset bank.
        self._legacy = {}
        self._native = None
        self._speech_type = None
        self._selected = False

    def select(self, speech_type):
        if self._selected:
            return
        evaluate = configured_read_evaluator()
        if evaluate is not None:
            factory = native_voice_fixed_speech_cache_for(evaluate)
            if factory is None or self._legacy:
                raise CoreBindingError()
            native = factory()
            if native is None:
                raise CoreBindingError()
            self._native = native
            self._speech_type = speech_type
            self._legacy = None
        self._selected = True  # explicit Python rollback if evaluator is None

    def get(self, text, default=None):
        if self._native is None:
            return self._legacy.get(text, default)
        result = self._native.get(text)
        if result is None:
            return default
        if (type(result) is not tuple or len(result) != 3
                or type(result[0]) is not bytes or type(result[1]) is not int
                or (result[2] is not None and type(result[2]) is not float)):
            raise CoreBindingError()
        return self._speech_type(*result)

    def __contains__(self, text):
        if self._native is None:
            return text in self._legacy
        return self._native.contains(text)

    def __setitem__(self, text, pcm):
        if self._native is None:
            self._legacy[text] = pcm
        else:
            self._native.put(text, bytes(pcm), pcm.sample_rate, pcm.applied_speed)

    def __delitem__(self, text):
        if self._native is None:
            del self._legacy[text]
        elif not self._native.remove(text):
            raise KeyError(text)

    def __len__(self):
        if self._native is None:
            return len(self._legacy)
        return self._native.length()


def decode_wait_manifest(content):
    evaluate = configured_read_evaluator()
    if evaluate is None:  # explicit Python rollback
        rows = json.loads(content)
        if len(rows) != 30:
            raise ValueError("expected 30 prerecorded wait phrases")
        return ((row["text"],row["file"]) for row in rows)
    decode = native_speech_wait_manifest_for(evaluate)
    if decode is None:
        raise CoreBindingError()
    rows = decode(content)
    if (type(rows) is not list or len(rows) != 30
            or any(type(row) is not tuple or len(row) != 2
                   or type(row[0]) is not str or type(row[1]) is not str for row in rows)):
        raise CoreBindingError()
    return rows
