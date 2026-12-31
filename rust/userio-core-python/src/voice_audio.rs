//! Private ABI3 adapters: bytes in/out; no media I/O or call state.

use pyo3::{exceptions::PyValueError, prelude::*, types::PyBytes};
use userio_core::voice_audio::{self, AudioError, ResampleState};

type LegacyState = (i32, ((i32, i32),));

fn audio_error(error: AudioError) -> PyErr {
    PyValueError::new_err(match error {
        AudioError::PartialSample => "PCM16 contains a partial sample",
        AudioError::Rate => "unsupported PCM sample rate",
        AudioError::State => "invalid PCM resampling state",
        AudioError::OutputSize => "PCM resampling output is too large",
    })
}

#[pyfunction]
#[pyo3(signature = (pcm, source_rate, target_rate, state))]
pub(crate) fn voice_resample_pcm16<'py>(
    py: Python<'py>,
    pcm: &[u8],
    source_rate: i32,
    target_rate: i32,
    state: Option<LegacyState>,
) -> PyResult<(Bound<'py, PyBytes>, LegacyState)> {
    let state = state.map(|(phase, ((previous, current),))| ResampleState {
        phase,
        previous,
        current,
    });
    let (output, state) = voice_audio::resample_pcm16(pcm, source_rate, target_rate, state)
        .map_err(audio_error)?;
    Ok((
        PyBytes::new(py, &output),
        (state.phase, ((state.previous, state.current),)),
    ))
}

#[pyfunction]
pub(crate) fn voice_pcm16_levels(pcm: &[u8]) -> PyResult<(u32, u32, bool)> {
    let levels = voice_audio::pcm16_levels(pcm).map_err(audio_error)?;
    Ok((levels.rms, levels.peak, levels.digital_silence))
}
