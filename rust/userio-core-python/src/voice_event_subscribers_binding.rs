use pyo3::{exceptions::PyValueError, prelude::*};
use userio_core::VoiceEventSubscribers;

#[pyclass]
pub(super) struct NativeVoiceEventSubscribers {
    state: VoiceEventSubscribers,
}
#[pymethods]
impl NativeVoiceEventSubscribers {
    fn subscribe(&mut self) -> PyResult<u64> {
        self.state.subscribe().map_err(PyValueError::new_err)
    }
    fn snapshot(&self) -> Vec<u64> {
        self.state.snapshot()
    }
    fn retire(&mut self, token: u64) -> bool {
        self.state.retire(token)
    }
}
#[pyfunction]
pub(super) fn voice_event_subscribers() -> NativeVoiceEventSubscribers {
    NativeVoiceEventSubscribers {
        state: VoiceEventSubscribers::default(),
    }
}
