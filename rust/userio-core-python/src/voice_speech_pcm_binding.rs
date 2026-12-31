//! Fixed selected speech PCM companions; no asset path or provider authority.
use pyo3::{prelude::*, types::PyBytes};
use userio_core::{convert_voice_pcm, voice_pcm_quality, VoicePcmError};

#[pyfunction]
pub(super) fn speech_pcm_convert<'py>(
    py: Python<'py>,
    pcm: &Bound<'_, PyBytes>,
    width: u8,
    channels: u8,
) -> PyResult<Bound<'py, PyBytes>> {
    let converted = convert_voice_pcm(pcm.as_bytes(), width, channels).map_err(|error| {
        let message = match error {
            VoicePcmError::UnsupportedChannels => {
                format!("unsupported WAV channel count: {channels}")
            }
            VoicePcmError::UnsupportedWidth => "unsupported WAV sample width".into(),
            VoicePcmError::InvalidSamples => "invalid WAV PCM samples".into(),
        };
        pyo3::exceptions::PyValueError::new_err(message)
    })?;
    Ok(PyBytes::new(py, &converted))
}

#[pyfunction]
pub(super) fn speech_pcm_quality(
    native_len: usize,
    checked: &Bound<'_, PyBytes>,
    text_len: usize,
) -> (u8, usize) {
    let (result, floor) = voice_pcm_quality(native_len, checked.as_bytes(), text_len);
    (result as u8, floor)
}
