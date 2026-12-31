use pyo3::{prelude::*, types::PyBytes};

#[pyfunction]
pub(super) fn voice_recognition_quality(text: &str, pcm: &Bound<'_, PyBytes>) -> bool {
    userio_core::voice_recognition_quality(text, pcm.as_bytes())
}
