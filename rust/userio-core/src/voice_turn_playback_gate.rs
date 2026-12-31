//! One actual call's pending VAD/STT candidates and confirmed playback stop.
#[derive(Default)]
pub struct VoiceTurnPlaybackGate {
    pending: u64,
    stopped: bool,
}

impl VoiceTurnPlaybackGate {
    pub fn pending(&self) -> u64 {
        self.pending
    }
    pub fn stopped(&self) -> bool {
        self.stopped
    }
    pub fn begin(&mut self) -> Result<(), &'static str> {
        self.pending = self
            .pending
            .checked_add(1)
            .ok_or("voice candidate overflow")?;
        Ok(())
    }
    pub fn finish(&mut self) {
        self.pending = self.pending.saturating_sub(1);
    }
    pub fn set_stop(&mut self) {
        self.stopped = true;
    }
    pub fn clear_stop(&mut self) {
        self.stopped = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_candidates_and_confirmed_stop_have_independent_lifetimes() {
        let mut gate = VoiceTurnPlaybackGate::default();
        gate.finish();
        assert_eq!(gate.pending(), 0);
        gate.begin().unwrap();
        gate.begin().unwrap();
        gate.set_stop();
        gate.finish();
        assert_eq!(gate.pending(), 1);
        assert!(gate.stopped());
        gate.clear_stop();
        assert_eq!(gate.pending(), 1);
        assert!(!gate.stopped());
        gate.finish();
        gate.finish();
        assert_eq!(gate.pending(), 0);
        gate.set_stop();
        assert!(gate.stopped());
    }
}
