//! One local, private ABI3 entry point. The Rust core owns all pure semantics.
use pyo3::{exceptions::PyValueError, prelude::*, types::PyBytes};

#[pyfunction]
fn evaluate<'py>(py: Python<'py>, raw: &Bound<'py, PyBytes>) -> PyResult<Bound<'py, PyBytes>> {
    let request = serde_json::from_slice(raw.as_bytes())
        .map_err(|_| PyValueError::new_err("invalid_core_request"))?;
    let result = userio_core::command::execute_pure(&request);
    let response = serde_json::to_vec(&result)
        .map_err(|_| PyValueError::new_err("invalid_core_response"))?;
    Ok(PyBytes::new(py, &response))
}

#[pymodule]
fn _userio_core(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(evaluate, module)?)?;
    Ok(())
}
