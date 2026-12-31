use pyo3::prelude::*;
use userio_core::VoiceTurnPlaybackGate;

#[pyclass]
pub(super) struct NativeVoiceTurnPlaybackGate {
    state: VoiceTurnPlaybackGate,
}

#[pymethods]
impl NativeVoiceTurnPlaybackGate {
    #[getter]
    fn pending(&self) -> u64 {
        self.state.pending()
    }
    #[getter]
    fn stopped(&self) -> bool {
        self.state.stopped()
    }
    fn begin(&mut self) -> PyResult<()> {
        self.state
            .begin()
            .map_err(pyo3::exceptions::PyRuntimeError::new_err)
    }
    fn finish(&mut self) {
        self.state.finish();
    }
    fn set_stop(&mut self) {
        self.state.set_stop();
    }
    fn clear_stop(&mut self) {
        self.state.clear_stop();
    }
}

#[pyfunction]
pub(super) fn voice_turn_playback_gate() -> NativeVoiceTurnPlaybackGate {
    NativeVoiceTurnPlaybackGate {
        state: VoiceTurnPlaybackGate::default(),
    }
}
