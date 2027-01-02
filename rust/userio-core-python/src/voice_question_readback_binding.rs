use pyo3::{exceptions::PyValueError, prelude::*};

#[pyfunction]
pub(super) fn voice_question_readback(raw: &str) -> PyResult<String> {
    userio_core::voice_question_readback(raw).map_err(PyValueError::new_err)
}
