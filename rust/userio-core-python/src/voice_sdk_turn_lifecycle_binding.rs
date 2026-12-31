use pyo3::prelude::*;
use userio_core::VoiceSdkTurnLifecycle;

#[pyclass]
pub(super) struct NativeVoiceSdkTurnLifecycle {
    state: VoiceSdkTurnLifecycle,
}
#[pymethods]
impl NativeVoiceSdkTurnLifecycle {
    #[getter]
    fn usable(&self) -> bool {
        self.state.usable()
    }
    #[pyo3(signature=(event))]
    fn ready(&mut self, event: Option<&str>) -> bool {
        self.state.ready(event)
    }
    fn begin_turn(&mut self, turn: &str) -> bool {
        self.state.begin_turn(turn)
    }
    #[pyo3(signature=(turn,event,response_turn))]
    fn settle(&mut self, turn: &str, event: Option<&str>, response_turn: Option<&str>) -> bool {
        self.state.settle(turn, event, response_turn)
    }
    fn fail_turn(&mut self, turn: &str) {
        self.state.fail_turn(turn);
    }
    fn close(&mut self) {
        self.state.close();
    }
}
#[pyfunction]
pub(super) fn voice_sdk_turn_lifecycle() -> NativeVoiceSdkTurnLifecycle {
    NativeVoiceSdkTurnLifecycle {
        state: VoiceSdkTurnLifecycle::default(),
    }
}
