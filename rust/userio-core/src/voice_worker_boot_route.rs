//! Existing one-call worker startup identity, no credentials/process/tool access.
//! The existing host supplies its route and digest only after configured selection.
pub type VoiceWorkerBootKey = (String, String, String, String, bool, bool);

#[derive(Default)]
pub struct VoiceWorkerBootRoute {
    current: Option<VoiceWorkerBootKey>,
}
impl VoiceWorkerBootRoute {
    pub fn matches(&self, key: &VoiceWorkerBootKey) -> bool {
        self.current.as_ref() == Some(key)
    }
    pub fn remember(&mut self, key: VoiceWorkerBootKey) {
        self.current = Some(key);
    }
    pub fn clear(&mut self) {
        self.current = None;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_boot_scope_and_effort_never_reuse_fallback() {
        let mut state = VoiceWorkerBootRoute::default();
        let fallback = (
            "model".into(),
            "fixture-url".into(),
            "synthetic".into(),
            "low".into(),
            true,
            false,
        );
        assert!(!state.matches(&fallback));
        state.remember(fallback.clone());
        assert!(state.matches(&fallback));
        let mut full = fallback.clone();
        full.4 = false;
        assert!(!state.matches(&full));
        state.remember(full.clone());
        let mut chain = full.clone();
        chain.5 = true;
        assert!(!state.matches(&chain));
        let mut effort = full.clone();
        effort.3 = "high".into();
        assert!(!state.matches(&effort));
        state.clear();
        assert!(!state.matches(&full));
    }
}
