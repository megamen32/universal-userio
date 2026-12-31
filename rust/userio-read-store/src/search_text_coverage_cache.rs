//! Dormant actual retained-runtime text coverage count and cache. No new
//! search authority, text data response, provider, index writer or transport.
use super::NativeReadReply;
use super::{configured_only, unavailable, ObservedSearchCoverageConfiguration};
use crate::{
    configured_owner_principal::VerifiedConfiguredOwner,
    search_coverage_projection::{CoverageAge, CoverageConfiguration, TextCoverageFacts},
    ReadStore,
};
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;

#[path = "coverage_ttl.rs"]
mod ttl;
#[cfg(test)]
use ttl::TTL;
use ttl::{CoverageKey, TimedCoverageMap};

#[derive(Clone, Copy)]
pub(super) struct Counts {
    pub(super) messages: u64,
    pub(super) conversations: u64,
}

/// Exact diagnostic metadata for one semantic/global or scoped status key.
/// Values do not grant permission, report readiness or authorize a result.
#[derive(Clone, Copy)]
pub(super) struct SemanticCounts {
    pub(super) checkpoint: u64,
    pub(super) max_rowid: u64,
    pub(super) live: u64,
    pub(super) indexed: u64,
    pub(super) chunks: u64,
    pub(super) pending: u64,
    pub(super) errors: u64,
    pub(super) partial: u64,
}

#[derive(Clone, Copy)]
enum CoverageValue {
    Text(Counts),
    Semantic(SemanticCounts),
}

pub(super) struct PendingCoverage {
    pub(super) counts: Counts,
    pub(super) age: CoverageAge,
    fresh: Option<(CoverageKey, Instant)>,
}

pub(super) struct PendingSemanticCoverage {
    pub(super) counts: SemanticCounts,
    pub(super) age: CoverageAge,
    fresh: Option<(CoverageKey, Instant)>,
}

#[derive(Debug)]
pub(super) enum SemanticCacheError<E> {
    Unavailable,
    Read(E),
}

/// Owned privately by the one retained NativeReadRuntimeHandle, not global
/// or caller-supplied. One key space and fresh-miss sweep for all three
/// legacy kinds, no raw mutation/clear or invented writer authority.
#[derive(Default)]
pub(in crate::read_process_startup::trusted_composition) struct TextCoverageCache {
    entries: TimedCoverageMap<CoverageValue>,
}

// Exactly the two legacy text_coverage COUNT predicates in one same-store
// SQLite statement/snapshot. No message content is returned. The observed
// admitted owner is the only input to the owner predicate.
fn read_counts(
    store: &ReadStore,
    owner: &crate::AdmittedOwner<'_>,
) -> Result<Counts, NativeReadReply> {
    let (messages,conversations):(i64,i64)=store.connection.query_row(
        "SELECT
           (SELECT COUNT(*) FROM main.messages WHERE user_id=?1 COLLATE BINARY AND deleted_at IS NULL
              AND length(trim(coalesce(body,'')))>0),
           (SELECT COUNT(*) FROM main.conversations WHERE user_id=?1 COLLATE BINARY)",
        [owner.user_id()],|row|Ok((row.get(0)?,row.get(1)?)))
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
        let admitted =
            crate::AdmittedOwner::from_admission(identity.user_id()).ok_or_else(unavailable)?;
        self.observe_admitted(store, &admitted, fingerprint, now)
    }

    fn observe_admitted(
        &mut self,
        store: &ReadStore,
        owner: &crate::AdmittedOwner<'_>,
        fingerprint: Option<&str>,
        now: Instant,
    ) -> Result<PendingCoverage, NativeReadReply> {
        let key = CoverageKey::Text {
            owner: owner.user_id().to_owned(),
            fingerprint: fingerprint.map(str::to_owned),
        };
        if let Some((value, seconds)) = self.entries.lookup(&key, now).map_err(|_| unavailable())? {
            let CoverageValue::Text(counts) = value else {
                return Err(unavailable());
            };
            // Valid cached path performs no coverage COUNT at all.
            return Ok(PendingCoverage {
                counts,
                age: CoverageAge::Cached(seconds),
                fresh: None,
            });
        }
        self.entries.sweep(now);
        let counts = read_counts(store, owner)?;
        Ok(PendingCoverage {
            counts,
            age: CoverageAge::Fresh,
            fresh: Some((key, now)),
        })
    }

    /// Actual semantic caller holds the same retained transaction and has
    /// already checked its bound owner, capability and config/namespace.
    /// Reuse precisely the existing text COUNT/cache, never a new text grant.
    pub(super) fn observe_text_in_snapshot<'store>(
        &mut self,
        store: &'store ReadStore,
        owner: &VerifiedConfiguredOwner<'store>,
        snapshot: &rusqlite::Transaction<'_>,
        fingerprint: Option<&str>,
        now: Instant,
    ) -> Result<PendingCoverage, NativeReadReply> {
        if !std::ptr::eq(&store.connection, &**snapshot) || snapshot.is_autocommit() {
            return Err(unavailable());
        }
        self.observe(store, owner, fingerprint, now)
    }

    /// The primary caller already rechecked its actual retained principal
    /// and capability in this exact snapshot, whether configured or stored.
    pub(super) fn observe_admitted_text_in_snapshot(
        &mut self,
        store: &ReadStore,
        owner: &crate::AdmittedOwner<'_>,
        snapshot: &rusqlite::Transaction<'_>,
        fingerprint: Option<&str>,
        now: Instant,
    ) -> Result<PendingCoverage, NativeReadReply> {
        if !std::ptr::eq(&store.connection, &**snapshot) || snapshot.is_autocommit() {
            return Err(unavailable());
        }
        self.observe_admitted(store, owner, fingerprint, now)
    }

    /// One actual global or scoped semantic key. Count callback belongs to
    /// the verified retained request's same snapshot and runs only on miss.
    pub(super) fn observe_semantic_in_snapshot<'store, E>(
        &mut self,
        store: &'store ReadStore,
        owner: &VerifiedConfiguredOwner<'store>,
        snapshot: &rusqlite::Transaction<'_>,
        fingerprint: &str,
        scope: &[&str],
        now: Instant,
        read: impl FnOnce() -> Result<SemanticCounts, E>,
    ) -> Result<PendingSemanticCoverage, SemanticCacheError<E>> {
        if !std::ptr::eq(&store.connection, &**snapshot)
            || snapshot.is_autocommit()
            || fingerprint.len() != 32
            || !fingerprint
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || scope.len() > 100
            || scope.iter().any(|id| {
                id.is_empty()
                    || id.contains('\0')
                    || id.chars().count() > 128
                    || id.trim_matches(|c: char| {
                        c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
                    }) != *id
            })
        {
            return Err(SemanticCacheError::Unavailable);
        }
        let identity = owner
            .current_identity(store)
            .map_err(|_| SemanticCacheError::Unavailable)?;
        let key = CoverageKey::Semantic {
            owner: identity.user_id().to_owned(),
            fingerprint: fingerprint.to_owned(),
            scope: (!scope.is_empty()).then(|| scope.iter().map(|id| (*id).to_owned()).collect()),
        };
        if let Some((value, seconds)) = self
            .entries
            .lookup(&key, now)
            .map_err(|_| SemanticCacheError::Unavailable)?
        {
            let CoverageValue::Semantic(counts) = value else {
                return Err(SemanticCacheError::Unavailable);
            };
            return Ok(PendingSemanticCoverage {
                counts,
                age: CoverageAge::Cached(seconds),
                fresh: None,
            });
        }
        self.entries.sweep(now);
        let counts = read().map_err(SemanticCacheError::Read)?;
        Ok(PendingSemanticCoverage {
            counts,
            age: CoverageAge::Fresh,
            fresh: Some((key, now)),
        })
    }

    // Only the actual enclosing same-retained proof publishes after
    // successful snapshot and full current request/config recheck.
    pub(super) fn publish_text(&mut self, pending: &mut PendingCoverage) {
        if let Some((key, at)) = pending.fresh.take() {
            self.entries
                .publish(key, CoverageValue::Text(pending.counts), at);
        }
    }

    pub(super) fn publish_semantic(&mut self, pending: &mut PendingSemanticCoverage) {
        if let Some((key, at)) = pending.fresh.take() {
            self.entries
                .publish(key, CoverageValue::Semantic(pending.counts), at);
        }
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
        let mut pending = cache.observe(store, owner, fingerprint, now)?;
        // Do not turn a changed identity/capability into an old observation
        // or publish fresh cache values from a refused request.
        self.runtime.recheck_private_retained_search(self.bound)?;
        cache.publish_text(&mut pending);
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
