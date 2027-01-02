"""Selected existing question caller input endpoint; no provider or caller grant."""
from universal_userio.rust_core_binding import (
    CoreBindingError, configured_read_evaluator, native_voice_question_utterance_for,
)


class LegacyQuestionUtterance:
    def __init__(self, utterance, endpoint, settings):
        self._factory, self._endpoint, self._settings = utterance, endpoint, settings
        self._said = utterance()

    def push(self, pcm):
        self._said, ended = self._endpoint(self._said, pcm, self._settings)
        if ended:
            result = self._said.pcm
            self._said = self._factory()
            return result
        return None

    def pending_pcm(self):
        return self._said.pcm


def create_question_utterance(legacy, endpoint, settings):
    evaluate = configured_read_evaluator()
    if evaluate is None:
        return LegacyQuestionUtterance(legacy, endpoint, settings)
    native = native_voice_question_utterance_for(evaluate)
    if native is None:
        raise CoreBindingError()
    return native(settings.voiced_rms, settings.end_silence, settings.max_utterance)
