//! In-process question gateway stream custody, after existing owner admission.
//! No target lookup, command, socket or dial authority.
use std::collections::{BTreeMap, VecDeque};

#[derive(Default)]
pub struct VoiceQuestionCustody {
    next_token: u64,
    pending: BTreeMap<String, (u64, bool)>,
    finished: VecDeque<String>,
}
impl VoiceQuestionCustody {
    pub fn expects(&self, call_id: &str) -> bool {
        self.pending.contains_key(call_id) || self.finished.iter().any(|id| id == call_id)
    }
    pub fn reserve(&mut self, call_id: &str) -> Result<Option<u64>, &'static str> {
        if self.expects(call_id) {
            return Ok(None);
        }
        self.next_token = self
            .next_token
            .checked_add(1)
            .ok_or("question call token exhausted")?;
        self.pending
            .insert(call_id.into(), (self.next_token, false));
        Ok(Some(self.next_token))
    }
    pub fn claim_attachment(&mut self, call_id: &str, token: u64) -> bool {
        match self.pending.get_mut(call_id) {
            Some(row) if *row == (token, false) => {
                *row = (token, true);
                true
            }
            _ => false,
        }
    }
    pub fn finish(&mut self, call_id: &str, token: u64) -> bool {
        if !self.pending.get(call_id).is_some_and(|row| row.0 == token) {
            return false;
        }
        self.pending.remove(call_id);
        if self.finished.len() == 256 {
            self.finished.pop_front();
        }
        self.finished.push_back(call_id.into());
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_attachment_and_bounded_late_receipt() {
        let mut state = VoiceQuestionCustody::default();
        let token = state.reserve("fixture").unwrap().unwrap();
        assert_eq!(state.reserve("fixture").unwrap(), None);
        assert!(!state.claim_attachment("fixture", token + 1));
        assert!(state.claim_attachment("fixture", token));
        assert!(!state.claim_attachment("fixture", token));
        assert!(!state.finish("fixture", token + 1));
        assert!(state.finish("fixture", token));
        assert!(state.expects("fixture"));
        assert_eq!(state.reserve("fixture").unwrap(), None);
        for id in 0..256 {
            let id = id.to_string();
            let token = state.reserve(&id).unwrap().unwrap();
            assert!(state.finish(&id, token));
        }
        assert!(!state.expects("fixture"));
    }
}
