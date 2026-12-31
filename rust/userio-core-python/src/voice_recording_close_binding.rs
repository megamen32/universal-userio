use pyo3::prelude::*;
use userio_core::VoiceRecordingClose;

#[pyclass]
pub(super) struct NativeVoiceRecordingClose {
    state: VoiceRecordingClose,
}

#[pymethods]
impl NativeVoiceRecordingClose {
    fn report_failure(&mut self, present: bool) -> bool {
        self.state.report_failure(present)
    }
    fn begin_finalize(&mut self) -> bool {
        self.state.begin_finalize()
    }
    fn finish_manifest(&mut self, present: bool) {
        self.state.finish_manifest(present);
    }
    fn begin_submission(&mut self) -> bool {
        self.state.begin_submission()
    }
    #[pyo3(signature=(status))]
    fn observe_receipt(&mut self, status: Option<&str>) -> bool {
        self.state.observe_receipt(status)
    }
}

#[pyfunction]
pub(super) fn voice_recording_close() -> NativeVoiceRecordingClose {
    NativeVoiceRecordingClose {
        state: VoiceRecordingClose::default(),
    }
}
