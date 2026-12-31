use pyo3::{prelude::*, types::PyBytes};
use userio_core::VoiceQuestionUtterance;

#[pyclass]
pub(super) struct NativeVoiceQuestionUtterance {
    state: VoiceQuestionUtterance,
}
#[pymethods]
impl NativeVoiceQuestionUtterance {
    fn push<'py>(
        &mut self,
        py: Python<'py>,
        pcm: &Bound<'_, PyBytes>,
    ) -> Option<Bound<'py, PyBytes>> {
        self.state
            .push(pcm.as_bytes())
            .map(|value| PyBytes::new(py, &value))
    }
    fn pending_pcm<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, self.state.pending_pcm())
    }
}
#[pyfunction]
pub(super) fn voice_question_utterance(
    voiced_rms: f64,
    end_silence: f64,
    max_utterance: f64,
) -> NativeVoiceQuestionUtterance {
    NativeVoiceQuestionUtterance {
        state: VoiceQuestionUtterance::new(voiced_rms, end_silence, max_utterance),
    }
}
