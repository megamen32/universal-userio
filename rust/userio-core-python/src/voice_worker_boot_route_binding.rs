use pyo3::prelude::*;
use userio_core::{VoiceWorkerBootKey, VoiceWorkerBootRoute};

#[pyclass]
pub(super) struct NativeVoiceWorkerBootRoute {
    state: VoiceWorkerBootRoute,
}
#[pymethods]
impl NativeVoiceWorkerBootRoute {
    fn matches(&self, key: VoiceWorkerBootKey) -> bool {
        self.state.matches(&key)
    }
    fn remember(&mut self, key: VoiceWorkerBootKey) {
        self.state.remember(key)
    }
    fn clear(&mut self) {
        self.state.clear()
    }
}
#[pyfunction]
pub(super) fn voice_worker_boot_route() -> NativeVoiceWorkerBootRoute {
    NativeVoiceWorkerBootRoute {
        state: VoiceWorkerBootRoute::default(),
    }
}
