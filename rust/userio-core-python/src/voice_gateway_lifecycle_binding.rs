//! The selected voice process owns one native lifecycle per existing controller.
use pyo3::prelude::*;
use userio_core::{VoiceGatewayLifecycle, VoiceLifecycleError, VoiceLifecycleStatus};

#[pyclass]
pub(super) struct NativeVoiceGatewayLifecycle {
    state: VoiceGatewayLifecycle,
}

fn unavailable(_: VoiceLifecycleError) -> PyErr {
    pyo3::exceptions::PyRuntimeError::new_err("native_voice_lifecycle_unavailable")
}

#[pymethods]
impl NativeVoiceGatewayLifecycle {
    #[getter]
    fn draining(&self) -> bool {
        self.state.draining()
    }

    #[getter]
    fn active_admissions(&self) -> u64 {
        self.state.active_admissions()
    }

    #[getter]
    fn active_audio(&self) -> u64 {
        self.state.active_audio()
    }

    fn maintenance(&mut self, action: &str, prepared: u64) -> PyResult<VoiceLifecycleStatus> {
        self.state.maintenance(action, prepared).map_err(|error| {
            let message = match error {
                VoiceLifecycleError::UnsupportedAction => "unsupported maintenance action",
                VoiceLifecycleError::CounterInvariant => "voice lifecycle unavailable",
            };
            pyo3::exceptions::PyValueError::new_err(message)
        })
    }

    fn begin_admission(&mut self) -> PyResult<bool> {
        self.state.begin_admission().map_err(unavailable)
    }

    fn end_admission(&mut self) -> PyResult<()> {
        self.state.end_admission().map_err(unavailable)
    }

    fn begin_audio(&mut self) -> PyResult<()> {
        self.state.begin_audio().map_err(unavailable)
    }

    fn end_audio(&mut self) -> PyResult<()> {
        self.state.end_audio().map_err(unavailable)
    }

    fn acquire_transport(&mut self, kind: &str) -> PyResult<Option<u64>> {
        self.state.acquire_transport(kind).map_err(unavailable)
    }

    fn release_transport(&mut self, token: u64) -> PyResult<()> {
        self.state.release_transport(token).map_err(unavailable)
    }

    fn allows_audio(&self, prepared: bool) -> bool {
        self.state.allows_audio(prepared)
    }
}

#[pyfunction]
pub(super) fn voice_gateway_lifecycle() -> NativeVoiceGatewayLifecycle {
    NativeVoiceGatewayLifecycle {
        state: VoiceGatewayLifecycle::default(),
    }
}
