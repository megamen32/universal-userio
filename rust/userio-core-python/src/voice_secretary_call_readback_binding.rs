use pyo3::prelude::*;

#[pyfunction]
pub(super) fn voice_secretary_call_readback(raw: &str) -> String {
    userio_core::voice_secretary_call_readback(raw)
}
