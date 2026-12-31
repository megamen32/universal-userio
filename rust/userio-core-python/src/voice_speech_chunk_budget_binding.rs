use pyo3::{exceptions::PyValueError, prelude::*};
use userio_core::VoiceSpeechChunkBudget;

#[pyclass]
pub(super) struct NativeVoiceSpeechChunkBudget {
    state: VoiceSpeechChunkBudget,
}
#[pymethods]
impl NativeVoiceSpeechChunkBudget {
    fn observe(&mut self, characters: u64, duration: f64, render_seconds: f64) -> PyResult<()> {
        self.state
            .observe(characters, duration, render_seconds)
            .map_err(PyValueError::new_err)
    }
    fn may_coalesce(&self, progress: bool) -> bool {
        self.state.may_coalesce(progress)
    }
    fn target_chars(&self, coverage_seconds: f64) -> PyResult<u32> {
        self.state
            .target_chars(coverage_seconds)
            .map_err(PyValueError::new_err)
    }
    fn can_merge(&self, current: u64, following: u64, progress: bool) -> bool {
        self.state.can_merge(current, following, progress)
    }
}
#[pyfunction]
pub(super) fn voice_speech_chunk_budget() -> NativeVoiceSpeechChunkBudget {
    NativeVoiceSpeechChunkBudget {
        state: VoiceSpeechChunkBudget::default(),
    }
}
