use pyo3::{
    exceptions::PyValueError,
    prelude::*,
    types::{PyDict, PyFloat, PyInt, PyList, PyString},
};
use userio_core::{recognized_voice_segments, VoiceProviderSegment};

fn text(value: &Bound<'_, PyAny>) -> PyResult<String> {
    value
        .cast::<PyString>()
        .map_err(|_| PyValueError::new_err("STT text contract"))?
        .to_str()
        .map(str::to_owned)
}

fn timestamp(value: Option<Bound<'_, PyAny>>) -> PyResult<f64> {
    let value = value.ok_or_else(|| PyValueError::new_err("STT segment timestamp"))?;
    if value.cast_exact::<PyInt>().is_err() && value.cast_exact::<PyFloat>().is_err() {
        return Err(PyValueError::new_err("STT segment timestamp"));
    }
    value.extract::<f64>()
}

#[pyfunction]
pub(super) fn voice_recognized_segments<'py>(
    py: Python<'py>,
    value: &Bound<'_, PyAny>,
    offset: f64,
    duration: f64,
) -> PyResult<Bound<'py, PyList>> {
    let (main_text, items) = if value.cast::<PyString>().is_ok() {
        (text(value)?, None)
    } else {
        let dict = value
            .cast::<PyDict>()
            .map_err(|_| PyValueError::new_err("STT text contract"))?;
        let main_text = text(
            &dict
                .get_item("text")?
                .ok_or_else(|| PyValueError::new_err("STT text contract"))?,
        )?;
        let items = match dict.get_item("segments")? {
            None => None,
            Some(items) => {
                let items = items
                    .cast::<PyList>()
                    .map_err(|_| PyValueError::new_err("STT segment capacity"))?;
                if items.len() > 1000 {
                    return Err(PyValueError::new_err("STT segment capacity"));
                }
                let mut parsed = Vec::with_capacity(items.len());
                for item in items.iter() {
                    let item = item
                        .cast::<PyDict>()
                        .map_err(|_| PyValueError::new_err("STT segment text"))?;
                    let raw = item
                        .get_item("text")?
                        .ok_or_else(|| PyValueError::new_err("STT segment text"))?;
                    let text = text(&raw).map_err(|_| PyValueError::new_err("STT segment text"))?;
                    parsed.push(VoiceProviderSegment {
                        start: timestamp(item.get_item("start")?)?,
                        end: timestamp(item.get_item("end")?)?,
                        text,
                    });
                }
                Some(parsed)
            }
        };
        (main_text, items)
    };
    let projected = recognized_voice_segments(&main_text, items, offset, duration)
        .map_err(PyValueError::new_err)?;
    let result = PyList::empty(py);
    for segment in projected {
        let row = PyDict::new(py);
        row.set_item("start", segment.start)?;
        row.set_item("end", segment.end)?;
        row.set_item("text", segment.text)?;
        row.set_item("timingSource", segment.timing_source)?;
        result.append(row)?;
    }
    Ok(result)
}
