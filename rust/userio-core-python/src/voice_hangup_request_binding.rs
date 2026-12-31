use pyo3::prelude::*;

#[pyfunction]
pub(super) fn voice_hangup_request(text: &str) -> bool {
    userio_core::voice_hangup_request(text)
}
