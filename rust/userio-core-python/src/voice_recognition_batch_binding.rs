use pyo3::{exceptions::PyValueError, prelude::*};
use userio_core::{RecognitionBatch, RecognitionReceipt};

#[pyfunction]
pub(super) fn voice_recognition_batch(rows: Vec<RecognitionReceipt>) -> PyResult<RecognitionBatch> {
    userio_core::voice_recognition_batch(rows).map_err(PyValueError::new_err)
}
