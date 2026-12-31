//! Call-local close custody. The original opened recorder and validated
//! manifest path remain with the effect adapter; this is not archive authority.
#[derive(Default, Debug, Eq, PartialEq)]
enum Phase {
    #[default]
    Open,
    Finalizing,
    Manifest,
    Submitting,
    Terminal,
}

#[derive(Default)]
pub struct VoiceRecordingClose {
    phase: Phase,
    failure_reported: bool,
}

impl VoiceRecordingClose {
    pub fn report_failure(&mut self, present: bool) -> bool {
        if !present || self.failure_reported {
            return false;
        }
        self.failure_reported = true;
        true
    }
    pub fn begin_finalize(&mut self) -> bool {
        if self.phase != Phase::Open {
            return false;
        }
        self.phase = Phase::Finalizing;
        true
    }
    pub fn finish_manifest(&mut self, present: bool) {
        if self.phase == Phase::Finalizing {
            self.phase = if present {
                Phase::Manifest
            } else {
                Phase::Terminal
            };
        }
    }
    pub fn begin_submission(&mut self) -> bool {
        if self.phase != Phase::Manifest {
            return false;
        }
        self.phase = Phase::Submitting;
        true
    }
    pub fn observe_receipt(&mut self, status: Option<&str>) -> bool {
        if self.phase != Phase::Submitting {
            return false;
        }
        self.phase = Phase::Terminal;
        matches!(
            status,
            Some("QUEUED" | "PROCESSING" | "COMPLETE" | "INCOMPLETE")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_observed_manifest_can_submit_once_and_failure_reports_once() {
        let mut state = VoiceRecordingClose::default();
        assert!(!state.report_failure(false));
        assert!(state.report_failure(true));
        assert!(!state.report_failure(true));
        assert!(!state.begin_submission());
        assert!(state.begin_finalize());
        assert!(!state.begin_finalize());
        assert!(!state.begin_submission());
        state.finish_manifest(true);
        assert!(state.begin_submission());
        assert!(!state.begin_submission());
        assert!(!state.observe_receipt(Some("UNKNOWN")));
        assert!(!state.observe_receipt(Some("QUEUED")));
        assert!(!state.begin_submission());
        let mut state = VoiceRecordingClose::default();
        assert!(state.begin_finalize());
        state.finish_manifest(false);
        assert!(!state.begin_submission());
        for status in ["QUEUED", "PROCESSING", "COMPLETE", "INCOMPLETE"] {
            let mut state = VoiceRecordingClose::default();
            assert!(state.begin_finalize());
            state.finish_manifest(true);
            assert!(state.begin_submission());
            assert!(state.observe_receipt(Some(status)));
            assert!(!state.begin_submission());
        }
    }
}
