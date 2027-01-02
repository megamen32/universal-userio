//! Existing private listener subscriber custody, no socket or admission authority.
use std::collections::BTreeSet;

#[derive(Default)]
pub struct VoiceEventSubscribers {
    next_token: u64,
    tokens: BTreeSet<u64>,
}

impl VoiceEventSubscribers {
    pub fn subscribe(&mut self) -> Result<u64, &'static str> {
        self.next_token = self
            .next_token
            .checked_add(1)
            .ok_or("voice subscriber token exhausted")?;
        self.tokens.insert(self.next_token);
        Ok(self.next_token)
    }
    pub fn snapshot(&self) -> Vec<u64> {
        self.tokens.iter().copied().collect()
    }
    pub fn retire(&mut self, token: u64) -> bool {
        self.tokens.remove(&token)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_connection_retirement_and_snapshot() {
        let mut registry = VoiceEventSubscribers::default();
        let a = registry.subscribe().unwrap();
        let b = registry.subscribe().unwrap();
        let snapshot = registry.snapshot();
        assert_eq!(snapshot, vec![a, b]);
        assert!(registry.retire(a));
        let c = registry.subscribe().unwrap();
        assert!(c > b);
        assert!(!registry.retire(a));
        assert_eq!(snapshot, vec![a, b]);
        assert_eq!(registry.snapshot(), vec![b, c]);
    }
}
