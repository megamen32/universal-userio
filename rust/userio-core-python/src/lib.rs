//! Local, private ABI3 bindings. The Rust core owns all pure semantics.
use pyo3::{
    exceptions::PyValueError,
    prelude::*,
    types::{PyBool, PyBytes, PyDict, PyFloat, PyInt, PyList, PyString, PyTuple},
    IntoPyObjectExt,
};
use serde_json::{Map, Number, Value};

// A bounded batch of the existing v1 envelopes, not a new domain command.
const MAX_BATCH: usize = 4096;
const MAX_DEPTH: usize = 127;

fn invalid_request() -> PyErr {
    PyValueError::new_err("invalid_core_request")
}

// Only plain builtin JSON-compatible values. Never call arbitrary Python
// conversion hooks, coerce booleans to numbers, or normalize object keys.
// Depth also bounds cycles without walking an arbitrary object graph.
fn from_python(value: &Bound<'_, PyAny>, depth: usize) -> PyResult<Value> {
    if depth > MAX_DEPTH {
        return Err(invalid_request());
    }
    if value.is_none() {
        return Ok(Value::Null);
    }
    if let Ok(value) = value.cast_exact::<PyString>() {
        return Ok(Value::String(
            value.to_str().map_err(|_| invalid_request())?.to_owned(),
        ));
    }
    if let Ok(value) = value.cast_exact::<PyBool>() {
        return Ok(Value::Bool(value.is_true()));
    }
    if let Ok(value) = value.cast_exact::<PyInt>() {
        if let Ok(n) = value.extract::<i64>() {
            return Ok(Value::Number(Number::from(n)));
        }
        if let Ok(n) = value.extract::<u64>() {
            return Ok(Value::Number(Number::from(n)));
        }
        // serde_json's existing wire parser owns out-of-range numeric semantics.
        // Exact builtin int formatting does not invoke user hooks.
        return serde_json::from_str(
            value
                .str()
                .map_err(|_| invalid_request())?
                .to_str()
                .map_err(|_| invalid_request())?,
        )
        .map_err(|_| invalid_request());
    }
    if let Ok(value) = value.cast_exact::<PyFloat>() {
        if !value.value().is_finite() {
            return Err(invalid_request());
        }
        // Preserve the wire parser's decimal-to-f64 rounding, including
        // negative zero. Floats are uncommon in the hot projection paths.
        return serde_json::from_str(
            value
                .repr()
                .map_err(|_| invalid_request())?
                .to_str()
                .map_err(|_| invalid_request())?,
        )
        .map_err(|_| invalid_request());
    }
    if let Ok(value) = value.cast_exact::<PyDict>() {
        let mut object = Map::new();
        for (key, item) in value.iter() {
            let key = key
                .cast_exact::<PyString>()
                .map_err(|_| invalid_request())?;
            let key = key.to_str().map_err(|_| invalid_request())?.to_owned();
            object.insert(key, from_python(&item, depth + 1)?);
        }
        return Ok(Value::Object(object));
    }
    if let Ok(value) = value.cast_exact::<PyList>() {
        return value
            .iter()
            .map(|item| from_python(&item, depth + 1))
            .collect::<PyResult<Vec<_>>>()
            .map(Value::Array);
    }
    if let Ok(value) = value.cast_exact::<PyTuple>() {
        return value
            .iter()
            .map(|item| from_python(&item, depth + 1))
            .collect::<PyResult<Vec<_>>>()
            .map(Value::Array);
    }
    Err(invalid_request())
}

fn to_python<'py>(py: Python<'py>, value: Value) -> PyResult<Bound<'py, PyAny>> {
    match value {
        Value::Null => Ok(py.None().into_bound(py)),
        Value::Bool(v) => v.into_bound_py_any(py),
        Value::String(v) => v.into_bound_py_any(py),
        Value::Number(v) => {
            if let Some(n) = v.as_i64() {
                n.into_bound_py_any(py)
            } else if let Some(n) = v.as_u64() {
                n.into_bound_py_any(py)
            } else {
                v.as_f64()
                    .ok_or_else(|| PyValueError::new_err("invalid_core_response"))?
                    .into_bound_py_any(py)
            }
        }
        Value::Array(values) => {
            let result = PyList::empty(py);
            for item in values {
                result.append(to_python(py, item)?)?;
            }
            Ok(result.into_any())
        }
        Value::Object(values) => {
            let result = PyDict::new(py);
            for (key, item) in values {
                result.set_item(key, to_python(py, item)?)?;
            }
            Ok(result.into_any())
        }
    }
}

#[pyfunction]
fn evaluate<'py>(py: Python<'py>, raw: &Bound<'py, PyBytes>) -> PyResult<Bound<'py, PyBytes>> {
    let request = serde_json::from_slice(raw.as_bytes())
        .map_err(|_| PyValueError::new_err("invalid_core_request"))?;
    let result = userio_core::command::execute_pure(&request);
    let response =
        serde_json::to_vec(&result).map_err(|_| PyValueError::new_err("invalid_core_response"))?;
    Ok(PyBytes::new(py, &response))
}

/// Evaluate independent v1 requests in order using the existing pure
/// allowlist. Logical errors retain their own correlated envelopes; invalid
/// Python object graphs abort the call with no partial result.
#[pyfunction]
fn evaluate_batch<'py>(
    py: Python<'py>,
    requests: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyList>> {
    let requests = requests
        .cast_exact::<PyList>()
        .map_err(|_| invalid_request())?;
    if requests.is_empty() || requests.len() > MAX_BATCH {
        return Err(invalid_request());
    }
    let responses = PyList::empty(py);
    for request in requests.iter() {
        // Keep one request/result in Rust memory at a time; effects are never
        // performed within this command boundary.
        request
            .cast_exact::<PyDict>()
            .map_err(|_| invalid_request())?;
        let request = from_python(&request, 0)?;
        responses.append(
            to_python(py, userio_core::command::execute_pure(&request))
                .map_err(|_| PyValueError::new_err("invalid_core_response"))?,
        )?;
    }
    Ok(responses)
}

#[pymodule]
fn _userio_core(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(evaluate, module)?)?;
    module.add_function(wrap_pyfunction!(evaluate_batch, module)?)?;
    Ok(())
}
