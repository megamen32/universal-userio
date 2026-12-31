//! Fixed selected speech PCM companions; no asset path or provider authority.
use pyo3::{prelude::*, types::PyBytes};
use userio_core::{decode_speech_wav, voice_pcm_quality, VoiceWavError};

#[pyfunction]
pub(super) fn speech_wav_decode<'py>(
    py: Python<'py>,
    content: &Bound<'_, PyBytes>,
) -> PyResult<(Bound<'py, PyBytes>, u32)> {
    let (pcm, rate) = decode_speech_wav(content.as_bytes()).map_err(|error| {
        let message = match error {
            VoiceWavError::InvalidHeader => "invalid WAV header",
            VoiceWavError::MissingFormatOrData => "fmt chunk and/or data chunk missing",
            VoiceWavError::DataBeforeFormat => "data chunk before fmt chunk",
            VoiceWavError::UnsupportedFormat => "unsupported WAV encoding",
            VoiceWavError::InvalidChannels => "unsupported WAV channel count",
            VoiceWavError::InvalidRate => "invalid speech PCM rate/processing metadata",
            VoiceWavError::InvalidWidth => "unsupported WAV sample width",
            VoiceWavError::Truncated => "truncated WAV chunk",
            VoiceWavError::InvalidSamples => "invalid WAV PCM samples",
        };
        pyo3::exceptions::PyValueError::new_err(message)
    })?;
    Ok((PyBytes::new(py, &pcm), rate))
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

#[pyfunction]
#[pyo3(signature = (pcm, source, target, state=None))]
pub(super) fn speech_pcm_resample<'py>(
    py: Python<'py>, pcm: &Bound<'_, PyBytes>, source: i32, target: i32,
    state: Option<userio_core::VoiceRateState>,
) -> PyResult<(Bound<'py, PyBytes>, userio_core::VoiceRateState)> {
    let (pcm,state) = userio_core::resample_voice_pcm(pcm.as_bytes(),source,target,state)
        .map_err(pyo3::exceptions::PyValueError::new_err)?;
    Ok((PyBytes::new(py,&pcm),state))
}
