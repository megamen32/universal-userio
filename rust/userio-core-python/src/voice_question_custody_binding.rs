use pyo3::{exceptions::PyValueError, prelude::*};
use userio_core::VoiceQuestionCustody;

#[pyclass]
pub(super) struct NativeVoiceQuestionCustody {
    state: VoiceQuestionCustody,
}
#[pymethods]
impl NativeVoiceQuestionCustody {
    fn expects(&self, call_id: &str) -> bool {
        self.state.expects(call_id)
    }
    fn reserve(&mut self, call_id: &str) -> PyResult<Option<u64>> {
        self.state.reserve(call_id).map_err(PyValueError::new_err)
    }
    fn claim_attachment(&mut self, call_id: &str, token: u64) -> bool {
        self.state.claim_attachment(call_id, token)
    }
    fn finish(&mut self, call_id: &str, token: u64) -> bool {
        self.state.finish(call_id, token)
    }
}
#[pyfunction]
pub(super) fn voice_question_custody() -> NativeVoiceQuestionCustody {
    NativeVoiceQuestionCustody {
        state: VoiceQuestionCustody::default(),
    }
}
