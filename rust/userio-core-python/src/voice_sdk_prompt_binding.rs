use pyo3::{
    prelude::*,
    types::{PyDict, PyList},
};

fn text_message<'py>(py: Python<'py>, role: &str, text: &str) -> PyResult<Bound<'py, PyDict>> {
    let part = PyDict::new(py);
    part.set_item("type", "text")?;
    part.set_item("text", text)?;
    let content = PyList::empty(py);
    content.append(part)?;
    let message = PyDict::new(py);
    message.set_item("role", role)?;
    message.set_item("content", content)?;
    Ok(message)
}

#[pyfunction]
pub(super) fn voice_sdk_prompt<'py>(
    py: Python<'py>,
    messages: &Bound<'_, PyList>,
    history: Vec<(String, String)>,
    prompt: String,
    interrupted: bool,
) -> PyResult<Bound<'py, PyList>> {
    let plan =
        userio_core::voice_sdk_prompt_plan(!messages.is_empty(), history, prompt, interrupted);
    let result = PyList::empty(py);
    // Exact original receipt objects, including unknown fields/numerics.
    for message in messages.iter() {
        result.append(message)?;
    }
    for (role, text) in plan.fallback {
        result.append(text_message(py, role, &text)?)?;
    }
    result.append(text_message(py, "user", &plan.user)?)?;
    Ok(result)
}
