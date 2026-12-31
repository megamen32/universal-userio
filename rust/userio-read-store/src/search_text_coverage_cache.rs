//! Dormant actual retained-runtime text coverage count and cache. No new
//! search authority, text data response, provider, index writer or transport.
use super::NativeReadReply;
use super::{configured_only, unavailable, ObservedSearchCoverageConfiguration};
use crate::{
    configured_owner_principal::VerifiedConfiguredOwner,
    search_coverage_projection::{CoverageAge, CoverageConfiguration, TextCoverageFacts},
    ReadStore,
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const TTL: Duration = Duration::from_secs(30);

// Same legacy ('text', user_id, fingerprint, ()) key. None represents the
// unconfigured empty fingerprint; configured fingerprints are nonempty.
#[derive(Eq, PartialEq, Hash)]
struct TextCoverageKey {
    owner: String,
    fingerprint: Option<String>,
}
#[derive(Clone, Copy)]
struct Counts {
    messages: u64,
    conversations: u64,
}
struct Entry {
    observed_at: Instant,
    counts: Counts,
}

struct PendingCoverage {
    counts: Counts,
    age: CoverageAge,
    fresh: Option<(TextCoverageKey, Entry)>,
}

/// Owned privately by the one retained NativeReadRuntimeHandle, not global
/// or caller-supplied. Its keys/counts and mutation operations are private.
#[derive(Default)]
pub(in crate::read_process_startup::trusted_composition) struct TextCoverageCache {
    entries: HashMap<TextCoverageKey, Entry>,
}

// Exactly the two legacy text_coverage COUNT predicates in one same-store
// SQLite statement/snapshot. No message content is returned. The observed
// configured owner receipt is the only input to the owner predicate.
fn read_counts<'store>(
    store: &'store ReadStore,
    owner: &VerifiedConfiguredOwner<'store>,
) -> Result<Counts, NativeReadReply> {
    let identity = owner.current_identity(store).map_err(|_| unavailable())?;
    let (messages,conversations):(i64,i64)=store.connection.query_row(
        "SELECT
           (SELECT COUNT(*) FROM main.messages WHERE user_id=?1 COLLATE BINARY AND deleted_at IS NULL
              AND length(trim(coalesce(body,'')))>0),
           (SELECT COUNT(*) FROM main.conversations WHERE user_id=?1 COLLATE BINARY)",
        [identity.user_id()],|row|Ok((row.get(0)?,row.get(1)?)))
        .map_err(|_|unavailable())?;
    Ok(Counts {
        messages: messages.try_into().map_err(|_| unavailable())?,
        conversations: conversations.try_into().map_err(|_| unavailable())?,
    })
}

impl TextCoverageCache {
    fn observe<'store>(
        &mut self,
        store: &'store ReadStore,
        owner: &VerifiedConfiguredOwner<'store>,
        fingerprint: Option<&str>,
        now: Instant,
    ) -> Result<PendingCoverage, NativeReadReply> {
        let identity = owner.current_identity(store).map_err(|_| unavailable())?;
        let key = TextCoverageKey {
            owner: identity.user_id().to_owned(),
            fingerprint: fingerprint.map(str::to_owned),
        };
        if let Some(entry) = self.entries.get(&key) {
            let age = now
                .checked_duration_since(entry.observed_at)
                .ok_or_else(unavailable)?;
            if age < TTL {
                // Legacy cached path performs no coverage COUNT at all.
                return Ok(PendingCoverage {
                    counts: entry.counts,
                    age: CoverageAge::Cached(age.as_secs() as u8),
                    fresh: None,
                });
            }
        }
        // Exactly the legacy fresh-miss expiry sweep; fingerprint changes
        // select another key, not an invented global cache reset.
        self.entries.retain(|_, entry| {
            now.checked_duration_since(entry.observed_at)
                .is_some_and(|age| age < TTL)
        });
        let counts = read_counts(store, owner)?;
        // Legacy timestamp is captured before counting, not afterwards.
        // Publish this cache entry only after the actual admission recheck.
        Ok(PendingCoverage {
            counts,
            age: CoverageAge::Fresh,
            fresh: Some((
                key,
                Entry {
                    observed_at: now,
                    counts,
                },
            )),
        })
    }

    // The legacy explicit whole-cache invalidation is after the successful
    // run_search_index commit. No native committed index writer exists in
    // this read-only runtime, so no fake post-commit hook or caller-clear
    // authority is supplied. Expiry and identity-key changes are real.
}

impl ObservedSearchCoverageConfiguration<'_, '_, '_> {
    /// Actual same-retained-runtime fresh/cached text fact for this exact
    /// already bound search and observed configuration identity. No caller
    /// selected owner, fingerprint, store, clock or coverage value.
    pub(in crate::read_process_startup::trusted_composition::configured_search_admission) fn observe_text_coverage(
        &self,
    ) -> Result<TextCoverageFacts<'_>, NativeReadReply> {
        self.observe_text_coverage_with_clock(Instant::now)
    }

    fn observe_text_coverage_with_clock(
        &self,
        clock: impl FnOnce() -> Instant,
    ) -> Result<TextCoverageFacts<'_>, NativeReadReply> {
        let config = self.rechecked_configuration()?;
        let fingerprint = match config {
            CoverageConfiguration::NotConfigured => None,
            CoverageConfiguration::Configured { fingerprint } => Some(fingerprint),
            CoverageConfiguration::Unverified => return Err(unavailable()),
        };
        let (runtime, _) = self.runtime.retained_pair();
        let store = runtime.service().store();
        let owner = configured_only(&self.bound.inner)?;
        let identity = owner.current_identity(store).map_err(|_| unavailable())?;
        let now = clock();
        let mut cache = runtime
            .search_text_coverage_cache
            .try_borrow_mut()
            .map_err(|_| unavailable())?;
        let pending = cache.observe(store, owner, fingerprint, now)?;
        // Do not turn a changed identity/capability into an old observation
        // or publish fresh cache values from a refused request.
        self.runtime.recheck_private_retained_search(self.bound)?;
        if let Some((key, entry)) = pending.fresh {
            cache.entries.insert(key, entry);
        }
        Ok(TextCoverageFacts {
            owner: identity.user_id(),
            fingerprint,
            messages: pending.counts.messages,
            conversations: pending.counts.conversations,
            age: pending.age,
        })
    }
}

#[cfg(test)]
#[path = "search_text_coverage_cache_tests.rs"]
mod tests;
