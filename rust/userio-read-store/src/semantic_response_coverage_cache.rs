//! Actual retained legacy text/global/scoped 30s cache observation. No
//! provider, writer, invented invalidation, new scope, hit/route activation
//! or complete HTTP envelope. Cache reuse rechecks current exact owner,
//! read capability, config and namespace first, even on a valid TTL hit.
use super::super::super::text_coverage_cache::{Counts, SemanticCacheError, SemanticCounts};
use super::{
    checkpoint, counts, nonnegative, observe_bound_snapshot, select_semantic_defaults,
    BoundQdrantQueryMetadata, CoverageObservationError, ObservedOrigin,
    SelectedSemanticQueryDefaults, SemanticQueryPreparationError, FRONTIER_SQL,
};
use crate::{
    search_coverage_projection::{
        project_search_coverage, CoverageAge, CoverageConfiguration, CoverageUnavailable,
        SemanticCoverageFacts, TextCoverageFacts,
    },
    AdmittedOwner,
};
use rusqlite::Transaction;
use serde_json::Value;
use std::time::Instant;

#[derive(Debug)]
pub(in super::super) enum ResponseCoverageError {
    Changed,
    CacheUnavailable,
    Configuration(SemanticQueryPreparationError),
    Observation(CoverageObservationError),
    Storage(rusqlite::Error),
}

// Exactly one legacy counted semantic/global or scope miss. The other
// valid cached kind is not counted, nor is the text count repeated.
fn read_semantic_kind(
    snapshot: &Transaction<'_>,
    owner: &str,
    fingerprint: &str,
    origin: ObservedOrigin,
    scope: &[&str],
) -> Result<SemanticCounts, CoverageObservationError> {
    let c = counts(snapshot, owner, fingerprint, scope)?;
    let checkpoint = checkpoint(snapshot, owner, fingerprint, origin)?;
    let max_rowid: i64 = snapshot.query_row(FRONTIER_SQL, [owner], |row| row.get(0))?;
    Ok(SemanticCounts {
        checkpoint,
        max_rowid: nonnegative(max_rowid)?,
        live: c.live,
        indexed: c.indexed,
        chunks: c.chunks,
        pending: c.pending,
        errors: c.errors,
        partial: c.partial,
    })
}

fn map_cache_error(error: SemanticCacheError<CoverageObservationError>) -> ResponseCoverageError {
    match error {
        SemanticCacheError::Unavailable => ResponseCoverageError::CacheUnavailable,
        SemanticCacheError::Read(error) => ResponseCoverageError::Observation(error),
    }
}

/// Actual diagnostic coverage fact batch. Each entry has its independent
/// legacy monotonic timestamp; cached observations are deliberately older,
/// not fresh current-row proof or index readiness. No raw owner/fingerprint
/// getter or complete result authority.
pub(in super::super) struct ObservedSemanticResponseCoverage<'proof, 'borrow, 'store, 'request> {
    request: &'proof BoundQdrantQueryMetadata<'borrow, 'store, 'request>,
    owner: String,
    fingerprint: String,
    scope: Vec<String>,
    text: (Counts, CoverageAge),
    global: (SemanticCounts, CoverageAge),
    scoped: Option<(SemanticCounts, CoverageAge)>,
}

impl ObservedSemanticResponseCoverage<'_, '_, '_, '_> {
    fn facts<'a>(
        &'a self,
        (c, age): (SemanticCounts, CoverageAge),
        scope: &'a [&'a str],
    ) -> SemanticCoverageFacts<'a> {
        SemanticCoverageFacts {
            owner: &self.owner,
            fingerprint: &self.fingerprint,
            scope,
            checkpoint: c.checkpoint,
            max_rowid: c.max_rowid,
            live: c.live,
            indexed: c.indexed,
            chunks: c.chunks,
            pending: c.pending,
            errors: c.errors,
            partial: c.partial,
            age,
        }
    }

    /// Existing exact coverage-only projection. The eventual response
    /// caller still needs its own actual current retained hit/status proof;
    /// no public envelope or successful search can be constructed here.
    pub(in super::super) fn project_coverage(
        &self,
        request: &BoundQdrantQueryMetadata<'_, '_, '_>,
        owner: &AdmittedOwner<'_>,
        scope: &[&str],
    ) -> Result<Value, CoverageUnavailable> {
        if !std::ptr::eq(self.request, request) {
            return Err(CoverageUnavailable);
        }
        if !self
            .scope
            .iter()
            .map(String::as_str)
            .eq(scope.iter().copied())
        {
            return Err(CoverageUnavailable);
        }
        let text = TextCoverageFacts {
            owner: &self.owner,
            fingerprint: Some(&self.fingerprint),
            messages: self.text.0.messages,
            conversations: self.text.0.conversations,
            age: self.text.1,
        };
        let global = self.facts(self.global, &[]);
        let scoped = self.scoped.map(|entry| self.facts(entry, scope));
        project_search_coverage(
            owner,
            CoverageConfiguration::Configured {
                fingerprint: &self.fingerprint,
            },
            scope,
            Some(&text),
            Some(&global),
            scoped.as_ref(),
        )
    }
}

impl<'borrow, 'store, 'request> BoundQdrantQueryMetadata<'borrow, 'store, 'request> {
    /// Actual legacy response coverage observation, before provider work in
    /// the future private orchestrator. Each cache hit/miss uses the exact
    /// verified retained semantic request, not the text-mode gate or raw ID.
    pub(in super::super) fn observe_private_semantic_response_coverage<'proof>(
        &'proof self,
    ) -> Result<
        ObservedSemanticResponseCoverage<'proof, 'borrow, 'store, 'request>,
        ResponseCoverageError,
    > {
        let defaults = select_semantic_defaults(|name| std::env::var_os(name))
            .map_err(ResponseCoverageError::Configuration)?;
        self.observe_response_coverage_with_clock(&defaults, Instant::now, || self.recheck())
    }

    fn observe_response_coverage_with_clock<'proof>(
        &'proof self,
        defaults: &SelectedSemanticQueryDefaults,
        mut clock: impl FnMut() -> Instant,
        mut recheck: impl FnMut() -> Result<(), SemanticQueryPreparationError>,
    ) -> Result<
        ObservedSemanticResponseCoverage<'proof, 'borrow, 'store, 'request>,
        ResponseCoverageError,
    > {
        // Full retained request/config recheck before opening any snapshot.
        recheck().map_err(ResponseCoverageError::Configuration)?;
        let (runtime, _) = self.runtime.retained_pair();
        let store = runtime.service().store();
        let snapshot = store
            .connection
            .unchecked_transaction()
            .map_err(ResponseCoverageError::Storage)?;
        let (verified, params) = self
            .bound
            .rechecked_snapshot_verified_owner(self.runtime, &snapshot)
            .map_err(|_| ResponseCoverageError::Changed)?;
        let current = observe_bound_snapshot(store, verified, params, defaults, &snapshot)
            .map_err(ResponseCoverageError::Configuration)?;
        if current != self.observed {
            return Err(ResponseCoverageError::Changed);
        }
        let identity = verified
            .current_identity(store)
            .map_err(|_| ResponseCoverageError::Changed)?;
        let scope: Vec<_> = params.conversation_ids.iter().map(String::as_str).collect();
        let fingerprint = &current.identity.fingerprint;
        let mut cache = runtime
            .search_text_coverage_cache
            .try_borrow_mut()
            .map_err(|_| ResponseCoverageError::CacheUnavailable)?;
        // Legacy counted() captures monotonic time independently before each
        // count. Same current identity/namespace already checked even if
        // these actual keys are fresh cache hits. No COUNT on valid hits.
        let mut text = cache
            .observe_text_in_snapshot(store, verified, &snapshot, Some(fingerprint), clock())
            .map_err(|_| ResponseCoverageError::CacheUnavailable)?;
        let mut global = cache
            .observe_semantic_in_snapshot(
                store,
                verified,
                &snapshot,
                fingerprint,
                &[],
                clock(),
                || {
                    read_semantic_kind(
                        &snapshot,
                        identity.user_id(),
                        fingerprint,
                        current.origin,
                        &[],
                    )
                },
            )
            .map_err(map_cache_error)?;
        let mut scoped = if scope.is_empty() {
            None
        } else {
            Some(
                cache
                    .observe_semantic_in_snapshot(
                        store,
                        verified,
                        &snapshot,
                        fingerprint,
                        &scope,
                        clock(),
                        || {
                            read_semantic_kind(
                                &snapshot,
                                identity.user_id(),
                                fingerprint,
                                current.origin,
                                &scope,
                            )
                        },
                    )
                    .map_err(map_cache_error)?,
            )
        };
        // Same transaction checks after all counted values, no nested
        // capability helper, no publication if any identity/mask changed.
        let (after_owner, after_params) = self
            .bound
            .rechecked_snapshot_verified_owner(self.runtime, &snapshot)
            .map_err(|_| ResponseCoverageError::Changed)?;
        let after = observe_bound_snapshot(store, after_owner, after_params, defaults, &snapshot)
            .map_err(ResponseCoverageError::Configuration)?;
        if after != current {
            return Err(ResponseCoverageError::Changed);
        }
        snapshot
            .rollback()
            .map_err(ResponseCoverageError::Storage)?;
        recheck().map_err(ResponseCoverageError::Configuration)?;
        // The retained runtime's single cache publishes pending misses only
        // after successful full request proof, retaining pre-count timestamps.
        // No fake committed index-writer invalidation is supplied.
        cache.publish_text(&mut text);
        cache.publish_semantic(&mut global);
        if let Some(scoped) = scoped.as_mut() {
            cache.publish_semantic(scoped);
        }
        Ok(ObservedSemanticResponseCoverage {
            request: self,
            owner: identity.user_id().to_owned(),
            fingerprint: fingerprint.to_owned(),
            scope: scope.iter().map(|id| (*id).to_owned()).collect(),
            text: (text.counts, text.age),
            global: (global.counts, global.age),
            scoped: scoped.map(|entry| (entry.counts, entry.age)),
        })
    }
}

#[cfg(test)]
#[path = "semantic_response_coverage_cache_tests.rs"]
mod tests;
