use pyo3::{exceptions::PyValueError, prelude::*, types::PyBytes};
use userio_core::VoiceVadDetector;

#[pyclass]
pub(super) struct NativeVoiceVadDetector {
    state: VoiceVadDetector,
}
#[pymethods]
impl NativeVoiceVadDetector {
    #[getter]
    fn started(&self) -> bool {
        self.state.started()
    }
    #[getter]
    fn soft_threshold(&self) -> i64 {
        self.state.soft_threshold()
    }
    fn is_soft_loud(&self, pcm: &Bound<'_, PyBytes>) -> PyResult<bool> {
        self.state
            .is_soft_loud(pcm.as_bytes())
            .map_err(PyValueError::new_err)
    }
    fn pending_pcm<'py>(&self, py: Python<'py>) -> Bound<'py, PyBytes> {
        PyBytes::new(py, &self.state.pending_pcm())
    }
    fn reset(&mut self) {
        self.state.reset()
    }
    fn push<'py>(
        &mut self,
        py: Python<'py>,
        pcm: &Bound<'_, PyBytes>,
    ) -> PyResult<Option<Bound<'py, PyBytes>>> {
        self.state
            .push(pcm.as_bytes())
            .map(|value| value.map(|p| PyBytes::new(py, &p)))
            .map_err(PyValueError::new_err)
    }
}
#[pyfunction]
pub(super) fn voice_vad_detector(
    threshold: i64,
    start_frames: usize,
    soft_threshold: i64,
    soft_start_frames: usize,
    end_silence_frames: usize,
    max_frames: usize,
) -> NativeVoiceVadDetector {
    NativeVoiceVadDetector {
        state: VoiceVadDetector::new(
            threshold,
            start_frames,
            soft_threshold,
            soft_start_frames,
            end_silence_frames,
            max_frames,
        ),
    }
}
