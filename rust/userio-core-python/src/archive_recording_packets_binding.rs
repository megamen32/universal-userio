use super::{archive_recording_packet_core, invalid_request};
use pyo3::{prelude::*, types::PyBytes};

/// Fixed packet observation after an accepted write. The caller retains
/// delivery and recording ownership; the result is only framing.
#[pyfunction]
pub(super) fn archive_recording_packets(
    py: Python<'_>,
    retained: &Bound<'_, PyBytes>,
    accepted: &Bound<'_, PyBytes>,
) -> PyResult<(Py<PyBytes>, Vec<Py<PyBytes>>)> {
    let (tail, audio) =
        archive_recording_packet_core::split(retained.as_bytes(), accepted.as_bytes())
            .map_err(|_| invalid_request())?;
    Ok((
        PyBytes::new(py, &tail).unbind(),
        audio
            .iter()
            .map(|pcm| PyBytes::new(py, pcm).unbind())
            .collect(),
    ))
}
