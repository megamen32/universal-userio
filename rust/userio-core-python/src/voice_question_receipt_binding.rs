use pyo3::{exceptions::PyValueError, prelude::*};
use userio_core::QuestionTalkEvidence;

#[pyfunction]
#[pyo3(signature=(request,attempt,call_id,actor,state,choices,talk=None))]
pub(super) fn voice_question_receipt(
    request: &str,
    attempt: &str,
    call_id: &str,
    actor: &str,
    state: &str,
    choices: Vec<(String, String)>,
    talk: Option<QuestionTalkEvidence>,
) -> PyResult<String> {
    userio_core::voice_question_receipt(request, attempt, call_id, actor, state, choices, talk)
        .map_err(PyValueError::new_err)
}
