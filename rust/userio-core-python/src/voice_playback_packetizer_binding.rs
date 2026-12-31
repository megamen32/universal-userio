//! Existing playback writer companion; no socket or caller authority.
use pyo3::{prelude::*, types::PyBytes};
use userio_core::PlaybackPacketizer;

#[pyclass]
pub(super) struct NativePlaybackPacketizer {
    state: PlaybackPacketizer,
}

#[pymethods]
impl NativePlaybackPacketizer {
    fn push(&mut self, pcm: &Bound<'_, PyBytes>) -> PyResult<()> {
        self.state
            .push(pcm.as_bytes())
            .map_err(pyo3::exceptions::PyValueError::new_err)
    }
    fn next_packet<'py>(&mut self, py: Python<'py>) -> Option<Bound<'py, PyBytes>> {
        self.state
            .next_packet()
            .map(|packet| PyBytes::new(py, &packet))
    }
    fn finish_packet<'py>(&mut self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyBytes>>> {
        self.state
            .finish_packet()
            .map(|packet| packet.map(|value| PyBytes::new(py, &value)))
            .map_err(pyo3::exceptions::PyValueError::new_err)
    }
    fn finish_unpadded_packet<'py>(
        &mut self,
        py: Python<'py>,
    ) -> PyResult<Option<Bound<'py, PyBytes>>> {
        self.state
            .finish_unpadded_packet()
            .map(|packet| packet.map(|value| PyBytes::new(py, &value)))
            .map_err(pyo3::exceptions::PyValueError::new_err)
    }
}

#[pyfunction]
pub(super) fn voice_playback_packetizer(rate: u32) -> PyResult<NativePlaybackPacketizer> {
    let state = PlaybackPacketizer::new(rate).map_err(pyo3::exceptions::PyValueError::new_err)?;
    Ok(NativePlaybackPacketizer { state })
}
