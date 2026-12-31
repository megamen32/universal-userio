//! Pure legacy coverage cache timing and identity keys. No authority or I/O.
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

pub(super) const TTL: Duration = Duration::from_secs(30);

#[derive(Debug, Eq, PartialEq, Hash)]
pub(super) enum CoverageKey {
    Text {
        owner: String,
        fingerprint: Option<String>,
    },
    Semantic {
        owner: String,
        fingerprint: String,
        scope: Option<Vec<String>>,
    },
}
#[derive(Debug, Eq, PartialEq)]
pub(super) struct InvalidClock;
struct Entry<V> {
    observed_at: Instant,
    value: V,
}
pub(super) struct TimedCoverageMap<V> {
    entries: HashMap<CoverageKey, Entry<V>>,
}
impl<V> Default for TimedCoverageMap<V> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
}

impl<V: Copy> TimedCoverageMap<V> {
    pub(super) fn lookup(
        &self,
        key: &CoverageKey,
        now: Instant,
    ) -> Result<Option<(V, u8)>, InvalidClock> {
        let Some(entry) = self.entries.get(key) else {
            return Ok(None);
        };
        let age = now
            .checked_duration_since(entry.observed_at)
            .ok_or(InvalidClock)?;
        if age < TTL {
            Ok(Some((entry.value, age.as_secs() as u8)))
        } else {
            Ok(None)
        }
    }
    // Called only on a fresh miss, exactly like legacy counted().
    pub(super) fn sweep(&mut self, now: Instant) {
        self.entries.retain(|_, entry| {
            now.checked_duration_since(entry.observed_at)
                .is_some_and(|age| age < TTL)
        });
    }
    pub(super) fn publish(&mut self, key: CoverageKey, value: V, observed_at: Instant) {
        self.entries.insert(key, Entry { observed_at, value });
    }
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
#[path = "coverage_ttl_tests.rs"]
mod tests;
