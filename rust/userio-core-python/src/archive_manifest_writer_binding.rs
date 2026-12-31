use super::{archive_manifest_writer, duplicate_archive_fileio, duplicate_writable_archive_fileio};
use pyo3::{prelude::*, types::PyBytes};

/// Fixed local manifest temp effect on the recorder-owned descriptor.
#[pyfunction]
pub(super) fn archive_manifest_write(
    py: Python<'_>,
    stream: &Bound<'_, PyAny>,
    payload: &Bound<'_, PyBytes>,
) -> PyResult<u64> {
    let unavailable =
        || pyo3::exceptions::PyRuntimeError::new_err("native_archive_manifest_write_failed");
    let file = duplicate_writable_archive_fileio(py, stream)?.ok_or_else(unavailable)?;
    archive_manifest_writer::write_manifest(&file, payload.as_bytes()).map_err(|_| unavailable())
}

/// Existing transcription artifact temp descriptor; no path/publication authority.
#[pyfunction]
pub(super) fn archive_artifact_write(
    py: Python<'_>,
    stream: &Bound<'_, PyAny>,
    payload: &Bound<'_, PyBytes>,
) -> PyResult<u64> {
    let unavailable =
        || pyo3::exceptions::PyRuntimeError::new_err("native_archive_artifact_write_failed");
    let file = duplicate_writable_archive_fileio(py, stream)?.ok_or_else(unavailable)?;
    archive_manifest_writer::write_artifact(&file, payload.as_bytes()).map_err(|_| unavailable())
}

#[pyfunction]
pub(super) fn voice_sdk_history_write(
    py: Python<'_>,
    stream: &Bound<'_, PyAny>,
    payload: &Bound<'_, PyBytes>,
) -> PyResult<u64> {
    let unavailable =
        || pyo3::exceptions::PyRuntimeError::new_err("native_sdk_history_write_failed");
    let file = duplicate_writable_archive_fileio(py, stream)?.ok_or_else(unavailable)?;
    archive_manifest_writer::write_sdk_history(&file, payload.as_bytes()).map_err(|_| unavailable())
}

#[pyfunction]
pub(super) fn voice_sdk_history_read<'py>(
    py: Python<'py>,
    stream: &Bound<'_, PyAny>,
) -> PyResult<Bound<'py, PyBytes>> {
    let unavailable = || pyo3::exceptions::PyValueError::new_err("native_sdk_history_read_failed");
    let file = duplicate_archive_fileio(py, stream)?.ok_or_else(unavailable)?;
    let payload = archive_manifest_writer::read_sdk_history(&file).map_err(|_| unavailable())?;
    Ok(PyBytes::new(py, &payload))
}
