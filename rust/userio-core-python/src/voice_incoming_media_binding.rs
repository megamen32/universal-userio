//! Incoming media processing only; no socket, recording or caller authority.
use pyo3::{prelude::*, types::PyBytes};
use userio_core::IncomingMedia;

#[pyclass]
pub(super) struct NativeIncomingMedia {
    state: IncomingMedia,
}

#[pymethods]
impl NativeIncomingMedia {
    fn classify(&self,kind:u8)->Option<i32> {
        IncomingMedia::classify(kind)
    }
    fn redact<'py>(&self,py:Python<'py>,pcm:&Bound<'_,PyBytes>,rate:i32,active:bool)
        -> PyResult<(Bound<'py,PyBytes>,Option<Bound<'py,PyBytes>>)> {
        let (clean,code)=IncomingMedia::redact(pcm.as_bytes(),rate,active)
            .map_err(pyo3::exceptions::PyValueError::new_err)?;
        Ok((PyBytes::new(py,&clean),code.map(|p|PyBytes::new(py,&p))))
    }
    fn partial<'py>(&self,py:Python<'py>,pcm:&Bound<'_,PyBytes>,active:bool)->Bound<'py,PyBytes> {
        PyBytes::new(py,&IncomingMedia::partial(pcm.as_bytes(),active))
    }
    fn archive<'py>(&mut self,py:Python<'py>,pcm:&Bound<'_,PyBytes>,source:i32,target:i32)
        -> PyResult<Bound<'py,PyBytes>> {
        self.state.archive(pcm.as_bytes(),source,target).map(|p|PyBytes::new(py,&p))
            .map_err(pyo3::exceptions::PyValueError::new_err)
    }
    fn recognition<'py>(&mut self,py:Python<'py>,pcm:&Bound<'_,PyBytes>,source:i32)
        -> PyResult<Bound<'py,PyBytes>> {
        self.state.recognition(pcm.as_bytes(),source).map(|p|PyBytes::new(py,&p))
            .map_err(pyo3::exceptions::PyValueError::new_err)
    }
}

#[pyfunction]
pub(super) fn voice_incoming_media()->NativeIncomingMedia {
    NativeIncomingMedia { state: IncomingMedia::default() }
}
