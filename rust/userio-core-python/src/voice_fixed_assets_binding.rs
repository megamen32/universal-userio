//! Host-owned fixed speech cache, no file or provider access.
use pyo3::{prelude::*, types::PyBytes};
use userio_core::FixedSpeechCache;

#[pyclass]
pub(super) struct NativeFixedSpeechCache {
    cache: FixedSpeechCache,
}

#[pymethods]
impl NativeFixedSpeechCache {
    #[pyo3(signature = (text, pcm, rate, speed=None))]
    fn put(&mut self, text: String, pcm: &Bound<'_, PyBytes>, rate: u32, speed: Option<f64>) -> PyResult<()> {
        self.cache.put(text,pcm.as_bytes().to_vec(),rate,speed)
            .map_err(pyo3::exceptions::PyValueError::new_err)
    }
    fn get<'py>(&self, py: Python<'py>, text: &str) -> Option<(Bound<'py, PyBytes>,u32,Option<f64>)> {
        self.cache.get(text).map(|row| (PyBytes::new(py,&row.pcm),row.rate,row.speed))
    }
    fn contains(&self,text: &str) -> bool { self.cache.contains(text) }
    fn length(&self) -> usize { self.cache.len() }
    fn remove(&mut self,text: &str) -> bool { self.cache.remove(text) }
}

#[pyfunction]
pub(super) fn voice_fixed_speech_cache() -> NativeFixedSpeechCache {
    NativeFixedSpeechCache { cache: FixedSpeechCache::default() }
}

#[pyfunction]
pub(super) fn speech_wait_manifest(content: &str) -> PyResult<Vec<(String,String)>> {
    userio_core::parse_wait_manifest(content).map_err(pyo3::exceptions::PyValueError::new_err)
}
