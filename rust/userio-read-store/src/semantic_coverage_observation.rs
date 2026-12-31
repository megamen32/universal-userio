//! Actual fresh legacy diagnostic coverage observations from one exact
//! retained semantic request, owner/config namespace and read snapshot.
//! No index readiness, cache publication, final envelope, provider, writer,
//! arbitrary owner/fingerprint, message body or public route.
use super::{
    observe_bound_snapshot, select_semantic_defaults, BoundQdrantQueryMetadata, ObservedOrigin,
    SelectedSemanticQueryDefaults, SemanticQueryPreparationError,
};
use crate::search_coverage_projection::{CoverageAge, SemanticCoverageFacts};
use rusqlite::{params, Transaction};

const LIVE_SQL: &str = r#"SELECT COUNT(*) FROM main.messages
 WHERE user_id=?1 COLLATE BINARY AND deleted_at IS NULL
 AND length(trim(coalesce(body,'')))>0
 AND (?2 IS NULL OR conversation_id COLLATE BINARY IN (SELECT value FROM json_each(?2)))"#;
const STATE_SQL: &str = r#"SELECT
 COUNT(CASE WHEN state='indexed' THEN 1 END),
 COALESCE(SUM(CASE WHEN state='indexed' THEN chunks ELSE 0 END),0),
 COUNT(CASE WHEN state='error' THEN 1 END),
 COUNT(CASE WHEN state='partial' THEN 1 END)
 FROM main.search_vector_state_v2
 WHERE user_id=?1 COLLATE BINARY AND fingerprint=?2 COLLATE BINARY
 AND (?3 IS NULL OR conversation_id COLLATE BINARY IN (SELECT value FROM json_each(?3)))"#;
const PENDING_SQL: &str = r#"SELECT COUNT(*) FROM main.search_vector_queue_v2 q
 LEFT JOIN main.messages m ON m.rowid=q.message_rowid AND m.user_id=q.user_id
 LEFT JOIN main.search_vector_state_v2 s ON s.message_rowid=q.message_rowid
   AND s.user_id=q.user_id AND s.fingerprint=q.fingerprint
 WHERE q.user_id=?1 COLLATE BINARY AND q.fingerprint=?2 COLLATE BINARY
 AND (?3 IS NULL OR COALESCE(m.conversation_id,s.conversation_id) COLLATE BINARY IN (SELECT value FROM json_each(?3)))"#;
const FRONTIER_SQL: &str = r#"SELECT COALESCE(MAX(rowid),0) FROM main.messages
 WHERE user_id=?1 COLLATE BINARY"#;
const CHECKPOINT_SQL: &str = r#"SELECT checkpoint FROM main.search_vector_namespace_v2
 WHERE user_id=?1 COLLATE BINARY AND fingerprint=?2 COLLATE BINARY LIMIT 2"#;

#[derive(Debug)]
pub(super) enum CoverageObservationError {
    Changed,
    InvalidCounts,
    Configuration(SemanticQueryPreparationError),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for CoverageObservationError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Clone, Copy)]
struct Counts {
    live: u64,
    indexed: u64,
    chunks: u64,
    pending: u64,
    errors: u64,
    partial: u64,
}

/// Private counts only, same observed diagnostic identity and requested scope.
/// This is *fresh* read evidence, not a legacy cached observation, completion
/// certification or a user-visible result/envelope. No arbitrary scope getter.
pub(super) struct ObservedFreshSemanticCoverage {
    owner: String,
    fingerprint: String,
    scope: Vec<String>,
    checkpoint: u64,
    max_rowid: u64,
    global: Counts,
    scoped: Option<Counts>,
}

impl ObservedFreshSemanticCoverage {
    fn facts<'a>(&'a self, counts: Counts, scope: &'a [&'a str]) -> SemanticCoverageFacts<'a> {
        SemanticCoverageFacts {
            owner: &self.owner,
            fingerprint: &self.fingerprint,
            scope,
            checkpoint: self.checkpoint,
            max_rowid: self.max_rowid,
            live: counts.live,
            indexed: counts.indexed,
            chunks: counts.chunks,
            pending: counts.pending,
            errors: counts.errors,
            partial: counts.partial,
            age: CoverageAge::Fresh,
        }
    }

    pub(super) fn global_facts(&self) -> SemanticCoverageFacts<'_> {
        self.facts(self.global, &[])
    }

    pub(super) fn scoped_facts<'a>(
        &'a self,
        scope: &'a [&'a str],
    ) -> Result<Option<SemanticCoverageFacts<'a>>, CoverageObservationError> {
        if !self
            .scope
            .iter()
            .map(String::as_str)
            .eq(scope.iter().copied())
        {
            return Err(CoverageObservationError::Changed);
        }
        Ok(self.scoped.map(|counts| self.facts(counts, scope)))
    }
}

fn nonnegative(value: i64) -> Result<u64, CoverageObservationError> {
    value
        .try_into()
        .map_err(|_| CoverageObservationError::InvalidCounts)
}

fn checkpoint(
    snapshot: &Transaction<'_>,
    owner: &str,
    fingerprint: &str,
    origin: ObservedOrigin,
) -> Result<u64, CoverageObservationError> {
    let mut statement = snapshot.prepare(CHECKPOINT_SQL)?;
    let mut rows = statement.query(params![owner, fingerprint])?;
    let value = match rows.next()? {
        Some(row) => Some(row.get::<_, i64>(0)?),
        None => None,
    };
    if rows.next()?.is_some() {
        return Err(CoverageObservationError::InvalidCounts);
    }
    // Legacy absence becomes 0 only for the already observed genuine
    // legacy fingerprint identity. A registered namespace cannot vanish,
    // a malformed checkpoint cannot impersonate zero.
    match (origin, value) {
        (ObservedOrigin::RegisteredV2, Some(value)) => nonnegative(value),
        (ObservedOrigin::LegacyFingerprintOnly, None) => Ok(0),
        _ => Err(CoverageObservationError::Changed),
    }
}

fn counts(
    snapshot: &Transaction<'_>,
    owner: &str,
    fingerprint: &str,
    scope: &[&str],
) -> Result<Counts, CoverageObservationError> {
    let selected = if scope.is_empty() {
        None
    } else {
        Some(serde_json::to_string(scope).map_err(|_| CoverageObservationError::InvalidCounts)?)
    };
    let live: i64 = snapshot.query_row(LIVE_SQL, params![owner, selected.as_deref()], |row| {
        row.get(0)
    })?;
    let (indexed, chunks, errors, partial): (i64, i64, i64, i64) = snapshot.query_row(
        STATE_SQL,
        params![owner, fingerprint, selected.as_deref()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let pending: i64 = snapshot.query_row(
        PENDING_SQL,
        params![owner, fingerprint, selected.as_deref()],
        |row| row.get(0),
    )?;
    Ok(Counts {
        live: nonnegative(live)?,
        indexed: nonnegative(indexed)?,
        chunks: nonnegative(chunks)?,
        pending: nonnegative(pending)?,
        errors: nonnegative(errors)?,
        partial: nonnegative(partial)?,
    })
}

fn observe_counts(
    snapshot: &Transaction<'_>,
    owner: &str,
    fingerprint: &str,
    origin: ObservedOrigin,
    scope: &[&str],
) -> Result<ObservedFreshSemanticCoverage, CoverageObservationError> {
    if snapshot.is_autocommit()
        || owner.is_empty()
        || fingerprint.len() != 32
        || !fingerprint
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || scope.len() > 100
        || scope.iter().any(|id| {
            id.is_empty()
                || id.contains('\0')
                || id.chars().count() > 128
                || id.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
                    != *id
        })
    {
        return Err(CoverageObservationError::InvalidCounts);
    }
    let frontier = checkpoint(snapshot, owner, fingerprint, origin)?;
    let max_rowid: i64 = snapshot.query_row(FRONTIER_SQL, [owner], |row| row.get(0))?;
    let global = counts(snapshot, owner, fingerprint, &[])?;
    let scoped = if scope.is_empty() {
        None
    } else {
        Some(counts(snapshot, owner, fingerprint, scope)?)
    };
    Ok(ObservedFreshSemanticCoverage {
        owner: owner.to_owned(),
        fingerprint: fingerprint.to_owned(),
        scope: scope.iter().map(|id| (*id).to_owned()).collect(),
        checkpoint: frontier,
        max_rowid: nonnegative(max_rowid)?,
        global,
        scoped,
    })
}

impl BoundQdrantQueryMetadata<'_, '_, '_> {
    /// Actual current retained semantic proof, config and namespace inside
    /// the very same transaction as the private hit producer. The caller
    /// must still bracket this with full retained request rechecks. Do not
    /// call on the legacy cached path; cache custody is a separate step.
    pub(super) fn observe_private_fresh_coverage_in_snapshot(
        &self,
        snapshot: &Transaction<'_>,
    ) -> Result<ObservedFreshSemanticCoverage, CoverageObservationError> {
        let defaults = select_semantic_defaults(|name| std::env::var_os(name))
            .map_err(CoverageObservationError::Configuration)?;
        self.observe_coverage_with_defaults(snapshot, &defaults)
    }

    pub(super) fn observe_coverage_with_defaults(
        &self,
        snapshot: &Transaction<'_>,
        defaults: &SelectedSemanticQueryDefaults,
    ) -> Result<ObservedFreshSemanticCoverage, CoverageObservationError> {
        let (runtime, _) = self.runtime.retained_pair();
        let store = runtime.service().store();
        if !std::ptr::eq(&store.connection, &**snapshot) || snapshot.is_autocommit() {
            return Err(CoverageObservationError::Changed);
        }
        let (verified, parameters) = self
            .bound
            .rechecked_snapshot_verified_owner(self.runtime, snapshot)
            .map_err(|_| CoverageObservationError::Changed)?;
        let current = observe_bound_snapshot(store, verified, parameters, defaults, snapshot)
            .map_err(CoverageObservationError::Configuration)?;
        if current != self.observed {
            return Err(CoverageObservationError::Changed);
        }
        let identity = verified
            .current_identity(store)
            .map_err(|_| CoverageObservationError::Changed)?;
        let scope: Vec<_> = parameters
            .conversation_ids
            .iter()
            .map(String::as_str)
            .collect();
        let observation = observe_counts(
            snapshot,
            identity.user_id(),
            &current.identity.fingerprint,
            current.origin,
            &scope,
        )?;
        self.bound
            .rechecked_snapshot_verified_owner(self.runtime, snapshot)
            .map_err(|_| CoverageObservationError::Changed)?;
        Ok(observation)
    }
}

#[path = "semantic_response_coverage_cache.rs"]
mod semantic_response_coverage_cache;
pub(super) use semantic_response_coverage_cache::ObservedSemanticResponseCoverage;

#[cfg(test)]
#[path = "semantic_coverage_observation_tests.rs"]
mod tests;
