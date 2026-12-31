use pyo3::prelude::*;

#[pyfunction]
pub(super) fn voice_reasoning_mode(text: &str, effort: &str) -> (Option<String>, String) {
    userio_core::voice_reasoning_mode(text, effort)
}
