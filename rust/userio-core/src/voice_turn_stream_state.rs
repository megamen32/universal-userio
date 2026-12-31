//! Actual per-turn streamed audio ownership/accounting; queues and clock are
//! supplied by the existing event-loop adapter, never generated here.
pub struct VoiceTurnStreamState {
    open: bool,
    started: f64,
    queued: f64,
    current: f64,
    playback_end: f64,
}
fn duration(value: f64) -> Result<f64, &'static str> {
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err("invalid speech audio duration")
    }
}
fn time(value: f64) -> Result<f64, &'static str> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err("invalid speech clock")
    }
}
impl VoiceTurnStreamState {
    pub fn new(started: f64) -> Result<Self, &'static str> {
        Ok(Self {
            open: true,
            started: time(started)?,
            queued: 0.0,
            current: 0.0,
            playback_end: 0.0,
        })
    }
    pub fn open(&self) -> bool {
        self.open
    }
    pub fn add_audio(&mut self, seconds: f64) -> Result<(), &'static str> {
        self.queued = duration(self.queued + duration(seconds)?)?;
        Ok(())
    }
    pub fn take_audio(&mut self, seconds: f64) -> Result<(), &'static str> {
        let seconds = duration(seconds)?;
        self.queued = (self.queued - seconds).max(0.0);
        self.current = seconds;
        Ok(())
    }
    pub fn playback_started(&mut self, now: f64, seconds: f64) -> Result<(), &'static str> {
        let end = time(time(now)? + duration(seconds)?)?;
        self.current = 0.0;
        self.playback_end = end;
        Ok(())
    }
    pub fn playback_finished(&mut self, now: f64) -> Result<(), &'static str> {
        self.playback_end = time(now)?;
        Ok(())
    }
    pub fn discard_current(&mut self) {
        self.current = 0.0;
    }
    pub fn coverage(&self, now: f64) -> Result<f64, &'static str> {
        duration((self.playback_end - time(now)?).max(0.0) + self.current + self.queued)
    }
    pub fn quiet_due(
        &self,
        now: f64,
        silence: f64,
        phrases_empty: bool,
        audio_empty: bool,
    ) -> Result<bool, &'static str> {
        Ok(
            time(now)? - self.started.max(self.playback_end) >= duration(silence)?
                && phrases_empty
                && audio_empty
                && self.current == 0.0
                && self.queued == 0.0,
        )
    }
    pub fn close(&mut self) {
        self.open = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_queue_coverage_and_idle_after_playback() {
        let mut state = VoiceTurnStreamState::new(1.0).unwrap();
        assert!(state.open());
        assert!(state.quiet_due(10.0, 9.0, true, true).unwrap());
        state.add_audio(2.0).unwrap();
        state.add_audio(1.0).unwrap();
        assert_eq!(state.coverage(10.0), Ok(3.0));
        state.take_audio(2.0).unwrap();
        assert_eq!(state.coverage(10.0), Ok(3.0));
        state.playback_started(10.0, 2.0).unwrap();
        assert_eq!(state.coverage(11.0), Ok(2.0));
        assert!(!state.quiet_due(30.0, 9.0, true, true).unwrap());
        state.playback_finished(12.0).unwrap();
        state.discard_current();
        state.take_audio(1.0).unwrap();
        state.discard_current();
        assert_eq!(state.coverage(13.0), Ok(0.0));
        assert!(state.quiet_due(21.0, 9.0, true, true).unwrap());
        state.close();
        assert!(!state.open());
    }
}
