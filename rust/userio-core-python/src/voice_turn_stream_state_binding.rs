use pyo3::{exceptions::PyValueError, prelude::*};
use userio_core::VoiceTurnStreamState;

#[pyclass]
pub(super) struct NativeVoiceTurnStreamState {
    state: VoiceTurnStreamState,
}
#[pymethods]
impl NativeVoiceTurnStreamState {
    #[getter]
    fn open(&self) -> bool {
        self.state.open()
    }
    fn add_audio(&mut self, duration: f64) -> PyResult<()> {
        self.state
            .add_audio(duration)
            .map_err(PyValueError::new_err)
    }
    fn take_audio(&mut self, duration: f64) -> PyResult<()> {
        self.state
            .take_audio(duration)
            .map_err(PyValueError::new_err)
    }
    fn playback_started(&mut self, now: f64, duration: f64) -> PyResult<()> {
        self.state
            .playback_started(now, duration)
            .map_err(PyValueError::new_err)
    }
    fn playback_finished(&mut self, now: f64) -> PyResult<()> {
        self.state
            .playback_finished(now)
            .map_err(PyValueError::new_err)
    }
    fn discard_current(&mut self) {
        self.state.discard_current();
    }
    fn coverage(&self, now: f64) -> PyResult<f64> {
        self.state.coverage(now).map_err(PyValueError::new_err)
    }
    fn quiet_due(
        &self,
        now: f64,
        silence: f64,
        phrases_empty: bool,
        audio_empty: bool,
    ) -> PyResult<bool> {
        self.state
            .quiet_due(now, silence, phrases_empty, audio_empty)
            .map_err(PyValueError::new_err)
    }
    fn close(&mut self) {
        self.state.close();
    }
}
#[pyfunction]
pub(super) fn voice_turn_stream_state(started: f64) -> PyResult<NativeVoiceTurnStreamState> {
    Ok(NativeVoiceTurnStreamState {
        state: VoiceTurnStreamState::new(started).map_err(PyValueError::new_err)?,
    })
}
