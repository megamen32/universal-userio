//! Persistent actual call-owned SDK worker turn custody, no tool authority.
use std::collections::BTreeSet;

#[derive(Default)]
enum Phase {
    #[default]
    Boot,
    Ready,
    Active(String),
    Poisoned,
    Closed,
}

#[derive(Default)]
pub struct VoiceSdkTurnLifecycle {
    phase: Phase,
    admitted: BTreeSet<String>,
}

impl VoiceSdkTurnLifecycle {
    pub fn usable(&self) -> bool {
        !matches!(self.phase, Phase::Poisoned | Phase::Closed)
    }
    pub fn ready(&mut self, event: Option<&str>) -> bool {
        if !matches!(self.phase, Phase::Boot) {
            return false;
        }
        if event == Some("ready") {
            self.phase = Phase::Ready;
            true
        } else {
            self.phase = Phase::Poisoned;
            false
        }
    }
    pub fn begin_turn(&mut self, turn: &str) -> bool {
        if !matches!(self.phase, Phase::Ready) || turn.is_empty() || self.admitted.contains(turn) {
            return false;
        }
        self.admitted.insert(turn.to_owned());
        self.phase = Phase::Active(turn.to_owned());
        true
    }
    pub fn settle(&mut self, turn: &str, event: Option<&str>, response_turn: Option<&str>) -> bool {
        if !matches!(&self.phase,Phase::Active(active) if active==turn) {
            return false;
        }
        if event == Some("result") && response_turn == Some(turn) {
            self.phase = Phase::Ready;
            true
        } else {
            self.phase = Phase::Poisoned;
            false
        }
    }
    pub fn fail_turn(&mut self, turn: &str) {
        if matches!(&self.phase,Phase::Active(active) if active==turn) {
            self.phase = Phase::Poisoned;
        }
    }
    pub fn close(&mut self) {
        self.phase = Phase::Closed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_turn_once_and_unknown_poison() {
        let mut state = VoiceSdkTurnLifecycle::default();
        assert!(!state.begin_turn("first"));
        assert!(state.ready(Some("ready")));
        assert!(state.begin_turn("first"));
        assert!(!state.begin_turn("second"));
        assert!(!state.settle("foreign", Some("result"), Some("foreign")));
        assert!(state.settle("first", Some("result"), Some("first")));
        assert!(!state.begin_turn("first"));
        assert!(state.begin_turn("second"));
        assert!(!state.settle("second", Some("result"), Some("old")));
        assert!(!state.usable());
        assert!(!state.begin_turn("third"));
        state.close();
        assert!(!state.usable());
    }
}
