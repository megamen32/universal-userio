//! Private serial recognition state, no provider or path access.
use pyo3::{prelude::*, types::PyBytes};
use userio_core::RecognitionState;

#[pyclass]
pub(super) struct NativeRecognitionState {
    state: RecognitionState,
}

#[pymethods]
impl NativeRecognitionState {
    fn clear(&mut self) { self.state.clear(); }

    #[pyo3(signature = (at, size))]
    fn separate<'py>(&mut self,py:Python<'py>,at:Option<f64>,size:usize)->PyResult<Option<Bound<'py,PyBytes>>> {
        self.state.separate(at,size).map(|p|p.map(|pcm|PyBytes::new(py,&pcm)))
            .map_err(pyo3::exceptions::PyValueError::new_err)
    }
    #[pyo3(signature = (pcm, at))]
    fn append<'py>(&mut self,py:Python<'py>,pcm:&Bound<'_,PyBytes>,at:Option<f64>)->PyResult<Bound<'py,PyBytes>> {
        self.state.append(pcm.as_bytes(),at).map(|v|PyBytes::new(py,v))
            .map_err(pyo3::exceptions::PyValueError::new_err)
    }
    fn snapshot<'py>(&self,py:Python<'py>)->Bound<'py,PyBytes> {
        PyBytes::new(py,self.state.snapshot())
    }
    fn elapsed(&mut self,seconds:f64)->PyResult<()> {
        self.state.elapsed(seconds).map_err(pyo3::exceptions::PyValueError::new_err)
    }
    fn saturated(&self)->bool { self.state.saturated() }
    fn next_utterance(&mut self)->PyResult<u64> {
        self.state.next_utterance().map_err(pyo3::exceptions::PyValueError::new_err)
    }
    fn take_recognized(&mut self)->(Option<f64>,f64,Option<f64>) {
        self.state.take_recognized()
    }
    fn next_evidence(&mut self)->PyResult<u64> {
        self.state.next_evidence().map_err(pyo3::exceptions::PyValueError::new_err)
    }
}

#[pyfunction]
pub(super) fn voice_recognition_state()->NativeRecognitionState {
    NativeRecognitionState { state: RecognitionState::default() }
}
