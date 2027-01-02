//! Dormant same-owner namespace identity observation from exact retained
//! search configuration. No index/readiness marker, active pointer, queue,
//! vector, body, provider, semantic route admission or write authority.
use super::{configured_only, ConfiguredCoverageIdentity, ObservedSearchCoverageConfiguration};
use crate::{configured_owner_principal::VerifiedConfiguredOwner, ReadStore};
use rusqlite::Connection;

const MAX_FINGERPRINTS_PER_OWNER: i64 = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum NamespaceObservationError {
    NotConfigured,
    Unavailable,
    CollectionConflict,
    NamespaceLimit,
    Unverified,
    MalformedIdentity,
    Changed,
}

impl NamespaceObservationError {
    pub(super) fn reason(self) -> &'static str {
        match self {
            Self::NotConfigured => "semantic search is not configured",
            Self::CollectionConflict => {
                "use a separate collection for a different embedding configuration"
            }
            Self::NamespaceLimit => "owner index namespace limit reached",
            Self::Unverified => "verify the exact index namespace before semantic search",
            Self::MalformedIdentity => "invalid index namespace identity",
            Self::Unavailable | Self::Changed => "index namespace unavailable",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ObservedOrigin {
    RegisteredV2,
    LegacyFingerprintOnly,
}

fn valid_fingerprint(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

// Fixed metadata queries only. A second row is corruption, never a choice.
// All inputs originate from the exact retained observation, not a request.
fn one_text(
    db: &Connection,
    sql: &str,
    values: &[&str],
) -> Result<Option<String>, NamespaceObservationError> {
    use NamespaceObservationError::*;
    let mut statement = db.prepare(sql).map_err(|_| Unavailable)?;
    let mut rows = statement
        .query(rusqlite::params_from_iter(values.iter().copied()))
        .map_err(|_| Unavailable)?;
    let Some(row) = rows.next().map_err(|_| Unavailable)? else {
        return Ok(None);
    };
    let value: String = row.get(0).map_err(|_| MalformedIdentity)?;
    if rows.next().map_err(|_| Unavailable)?.is_some() {
        return Err(MalformedIdentity);
    }
    Ok(Some(value))
}

fn registered_collection(
    db: &Connection,
    owner: &str,
    fingerprint: &str,
) -> Result<Option<String>, NamespaceObservationError> {
    let value = one_text(
        db,
        "SELECT collection FROM main.search_vector_namespace_v2
         WHERE user_id=?1 COLLATE BINARY AND fingerprint=?2 COLLATE BINARY LIMIT 2",
        &[owner, fingerprint],
    )?;
    if value.as_deref() == Some("") {
        return Err(NamespaceObservationError::MalformedIdentity);
    }
    Ok(value)
}

pub(super) fn observe_snapshot(
    db: &Connection,
    owner: &str,
    current: &ConfiguredCoverageIdentity,
) -> Result<ObservedOrigin, NamespaceObservationError> {
    use NamespaceObservationError::*;
    if owner.is_empty() || current.collection.is_empty() || !valid_fingerprint(&current.fingerprint)
    {
        return Err(MalformedIdentity);
    }
    let same_collection = one_text(
        db,
        "SELECT fingerprint FROM main.search_vector_namespace_v2
         WHERE user_id=?1 COLLATE BINARY AND collection=?2 COLLATE BINARY LIMIT 2",
        &[owner, &current.collection],
    )?;
    if let Some(fingerprint) = same_collection {
        if fingerprint != current.fingerprint {
            return Err(CollectionConflict);
        }
        // Exact registered reuse does not count namespaces or read legacy
        // fingerprint metadata: preserve the legacy early-return ordering.
        let registered = registered_collection(db, owner, &current.fingerprint)?;
        if registered.as_deref() != Some(current.collection.as_str()) {
            return Err(MalformedIdentity);
        }
        return Ok(ObservedOrigin::RegisteredV2);
    }

    let count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM main.search_vector_namespace_v2 WHERE user_id=?1 COLLATE BINARY",
            [owner],
            |r| r.get(0),
        )
        .map_err(|_| Unavailable)?;
    if count < 0 {
        return Err(MalformedIdentity);
    }
    // The old exact fingerprint is observed as identity metadata only.
    // No checkpoint, completion marker, active pointer or marker write.
    let key = format!("fingerprint:{owner}");
    let legacy = one_text(
        db,
        "SELECT value FROM main.search_vector_meta WHERE name=?1 COLLATE BINARY LIMIT 2",
        &[&key],
    )?
    .unwrap_or_default();
    if !legacy.is_empty() && !valid_fingerprint(&legacy) {
        return Err(MalformedIdentity);
    }
    let reserved_legacy = !legacy.is_empty()
        && legacy != current.fingerprint
        && registered_collection(db, owner, &legacy)?.is_none();
    let capacity = MAX_FINGERPRINTS_PER_OWNER - if reserved_legacy { 1 } else { 0 };
    if count >= capacity {
        return Err(NamespaceLimit);
    }

    if let Some(collection) = registered_collection(db, owner, &current.fingerprint)? {
        // A fingerprint includes the collection. A registered row claiming
        // the same fingerprint under a different collection is incoherent,
        // not an exact identity or permission to query another namespace.
        if collection != current.collection {
            return Err(MalformedIdentity);
        }
        return Ok(ObservedOrigin::RegisteredV2);
    }
    if legacy == current.fingerprint {
        return Ok(ObservedOrigin::LegacyFingerprintOnly);
    }
    Err(Unverified)
}

fn observe_same_store<'store>(
    store: &'store ReadStore,
    owner: &VerifiedConfiguredOwner<'store>,
    current: &ConfiguredCoverageIdentity,
) -> Result<ObservedOrigin, NamespaceObservationError> {
    let identity = owner
        .current_identity(store)
        .map_err(|_| NamespaceObservationError::Unavailable)?;
    // One coherent read-only namespace snapshot; no storage or config open,
    // no row changes and no commit/readiness assertion.
    let snapshot = store
        .connection
        .unchecked_transaction()
        .map_err(|_| NamespaceObservationError::Unavailable)?;
    let observation = observe_snapshot(&snapshot, identity.user_id(), current);
    snapshot
        .rollback()
        .map_err(|_| NamespaceObservationError::Unavailable)?;
    observation
}

/// Opaque exact configuration identity observation only. A V2 registration
/// or legacy fingerprint is not provider readiness, semantic route admission,
/// actual index scope, data completeness or permission to query anything.
pub(super) struct ObservedSemanticNamespace<'borrow, 'config, 'store, 'request> {
    configuration: &'borrow ObservedSearchCoverageConfiguration<'config, 'store, 'request>,
    origin: ObservedOrigin,
}

impl ObservedSearchCoverageConfiguration<'_, '_, '_> {
    fn current_namespace_origin(&self) -> Result<ObservedOrigin, NamespaceObservationError> {
        self.runtime
            .recheck_private_retained_search(self.bound)
            .map_err(|_| NamespaceObservationError::Unavailable)?;
        let current = self
            .identity
            .as_ref()
            .ok_or(NamespaceObservationError::NotConfigured)?;
        let (runtime, _policy) = self.runtime.retained_pair();
        let store = runtime.service().store();
        let owner = configured_only(&self.bound.inner)
            .map_err(|_| NamespaceObservationError::Unavailable)?;
        let origin = observe_same_store(store, owner, current)?;
        self.runtime
            .recheck_private_retained_search(self.bound)
            .map_err(|_| NamespaceObservationError::Unavailable)?;
        Ok(origin)
    }
}

impl<'config, 'store, 'request> ObservedSearchCoverageConfiguration<'config, 'store, 'request> {
    /// Actual same-retained owner/config identity, no arbitrary namespace or
    /// configured settings arguments. This remains a dormant metadata source
    /// from the existing exact text route; semantic route admission is separate.
    pub(super) fn observe_semantic_namespace(
        &self,
    ) -> Result<ObservedSemanticNamespace<'_, 'config, 'store, 'request>, NamespaceObservationError>
    {
        let origin = self.current_namespace_origin()?;
        Ok(ObservedSemanticNamespace {
            configuration: self,
            origin,
        })
    }
}

impl ObservedSemanticNamespace<'_, '_, '_, '_> {
    /// Reobserve the exact same bound identity and registration origin.
    /// No generic owner, namespace selector or positive readiness is exposed.
    pub(super) fn recheck(&self) -> Result<(), NamespaceObservationError> {
        if self.configuration.current_namespace_origin()? != self.origin {
            return Err(NamespaceObservationError::Changed);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "semantic_namespace_observation_tests.rs"]
mod tests;
