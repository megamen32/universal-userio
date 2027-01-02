//! Actual per-turn adaptive TTS chunk sizing from observed render/playback.
#[derive(Default)]
pub struct VoiceSpeechChunkBudget {
    characters: u64,
    duration: f64,
    render_seconds: f64,
    observed: bool,
}

impl VoiceSpeechChunkBudget {
    pub fn observe(
        &mut self,
        characters: u64,
        duration: f64,
        render_seconds: f64,
    ) -> Result<(), &'static str> {
        if !duration.is_finite()
            || duration < 0.0
            || !render_seconds.is_finite()
            || render_seconds < 0.0
        {
            return Err("invalid speech render observation");
        }
        let count = self
            .characters
            .checked_add(characters)
            .ok_or("speech budget overflow")?;
        let total = self.duration + duration;
        if !total.is_finite() {
            return Err("speech budget overflow");
        }
        self.characters = count;
        self.duration = total;
        self.render_seconds = render_seconds;
        self.observed = true;
        Ok(())
    }
    pub fn may_coalesce(&self, progress: bool) -> bool {
        self.observed && !progress
    }
    pub fn target_chars(&self, coverage_seconds: f64) -> Result<u32, &'static str> {
        if !coverage_seconds.is_finite() || coverage_seconds < 0.0 {
            return Err("invalid speech coverage");
        }
        let rate = self.characters as f64 / self.duration.max(0.001);
        let target = (self.render_seconds.max(coverage_seconds) * rate).ceil();
        if !target.is_finite() {
            return Err("speech budget overflow");
        }
        Ok(target.clamp(20.0, 480.0) as u32)
    }
    pub fn can_merge(&self, current: u64, following: u64, progress: bool) -> bool {
        !progress
            && current
                .checked_add(1)
                .and_then(|n| n.checked_add(following))
                .is_some_and(|n| n <= 480)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_first_progress_and_coverage_budget() {
        let mut state = VoiceSpeechChunkBudget::default();
        assert!(!state.may_coalesce(false));
        assert_eq!(state.target_chars(0.0), Ok(20));
        state.observe(100, 2.0, 0.5).unwrap();
        assert!(state.may_coalesce(false));
        assert!(!state.may_coalesce(true));
        assert_eq!(state.target_chars(0.0), Ok(25));
        assert_eq!(state.target_chars(3.0), Ok(150));
        assert_eq!(state.target_chars(100.0), Ok(480));
        assert!(state.can_merge(239, 240, false));
        assert!(!state.can_merge(240, 240, false));
        assert!(!state.can_merge(1, 1, true));
    }
}
