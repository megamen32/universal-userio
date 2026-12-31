use pyo3::prelude::*;

#[pyfunction]
pub(super) fn voice_question_admission(raw: &str, configuration: &str) -> String {
    userio_core::voice_question_admission(raw, configuration)
}
