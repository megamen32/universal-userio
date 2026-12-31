use pyo3::{
    exceptions::{PyTimeoutError, PyValueError},
    prelude::*,
    types::PyBytes,
};
use userio_core::VoiceTranscriptionCursor;

#[pyclass]
pub(super) struct NativeVoiceTranscriptionCursor {
    state: VoiceTranscriptionCursor,
}

#[pymethods]
impl NativeVoiceTranscriptionCursor {
    fn next(&mut self, pcm: &Bound<'_, PyBytes>, elapsed: f64) -> PyResult<(f64, f64, bool)> {
        self.state.next(pcm.as_bytes(), elapsed).map_err(|error| {
            if error == "transcription deadline" {
                PyTimeoutError::new_err(error)
            } else {
                PyValueError::new_err(error)
            }
        })
    }
}

#[pyfunction]
pub(super) fn voice_transcription_cursor(rate: u32) -> PyResult<NativeVoiceTranscriptionCursor> {
    Ok(NativeVoiceTranscriptionCursor {
        state: VoiceTranscriptionCursor::new(rate).map_err(PyValueError::new_err)?,
    })
}

#[pyfunction]
pub(super) fn voice_digital_silence(pcm: &Bound<'_, PyBytes>) -> PyResult<bool> {
    userio_core::voice_digital_silence(pcm.as_bytes()).map_err(PyValueError::new_err)
}
