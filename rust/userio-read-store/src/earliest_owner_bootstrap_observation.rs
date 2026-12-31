//! Observe only the legacy durable bootstrap success branch, behind the
//! already-retained verified configured identity on the same read store.
//! Never repairs a missing setting, creates an owner or establishes writable
//! custody. No runtime route or startup execution is activated here.

use super::{ConfiguredOwnerError, ConfiguredOwnerFacts, VerifiedConfiguredOwner};
use crate::ReadStore;

// Legacy _bootstrap_owner orders owners exclusively by created_at. Fetch at
// most two earliest candidates to detect a tie instead of guessing its winner.
// The configured setting, retained identity fields and earliest comparison
// are all observed within this one SQLite statement snapshot.
pub(crate) const EARLIEST_CONFIGURED_QUERY: &str = r#"
WITH earliest AS (
  SELECT id, created_at FROM main.users
  WHERE role='owner' COLLATE BINARY ORDER BY created_at LIMIT 2
), first_owner AS (
  SELECT id, created_at FROM earliest ORDER BY created_at LIMIT 1
)
SELECT s.value, u.id, u.username, u.role, e.id, e.created_at,
       (SELECT count(*) FROM earliest WHERE created_at = e.created_at)
FROM main.settings s LEFT JOIN main.users u ON u.id=s.value
LEFT JOIN first_owner e ON 1
WHERE s.key='service_owner_user_id' COLLATE BINARY LIMIT 2
"#;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BootstrapObservationError {
    RetainedOwner(ConfiguredOwnerError),
    StorageUnavailable,
    MissingDurableIdentity,
    AmbiguousDurableIdentity,
    InvalidOwnerMetadata,
    AmbiguousEarliestOwner,
    NotEarliestConfiguredOwner,
    RetainedIdentityChanged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BootstrapBlocker {
    MissingWritableCustody,
}

/// A read-only observation of the existing durable match, not a principal
/// or migration completion. Its facts remain borrowed from the original
/// read-store receipt. No new owner/default identity can be manufactured.
pub(crate) struct ExistingBootstrapObservation<'a> {
    facts: &'a ConfiguredOwnerFacts,
}

impl ExistingBootstrapObservation<'_> {
    pub(crate) fn configured_facts(&self) -> &ConfiguredOwnerFacts {
        self.facts
    }

    pub(crate) fn blocked(&self) -> BootstrapBlocker {
        BootstrapBlocker::MissingWritableCustody
    }
}

impl VerifiedConfiguredOwner<'_> {
    pub(crate) fn observe_earliest_bootstrap<'a>(
        &'a self,
        store: &ReadStore,
    ) -> Result<ExistingBootstrapObservation<'a>, BootstrapObservationError> {
        use BootstrapObservationError::*;
        // Reobserve existing configured identity and require exact same
        // read-only store. No raw owner input and no fallback receipt.
        let facts = self.current_identity(store).map_err(RetainedOwner)?;
        let mut statement = store
            .connection
            .prepare(EARLIEST_CONFIGURED_QUERY)
            .map_err(|_| StorageUnavailable)?;
        let mut rows = statement.query([]).map_err(|_| StorageUnavailable)?;
        let Some(row) = rows.next().map_err(|_| StorageUnavailable)? else {
            return Err(MissingDurableIdentity);
        };
        let setting: Option<String> = row.get(0).map_err(|_| InvalidOwnerMetadata)?;
        let user_id: Option<String> = row.get(1).map_err(|_| InvalidOwnerMetadata)?;
        let username: Option<String> = row.get(2).map_err(|_| InvalidOwnerMetadata)?;
        let role: Option<String> = row.get(3).map_err(|_| InvalidOwnerMetadata)?;
        let earliest: Option<String> = row.get(4).map_err(|_| InvalidOwnerMetadata)?;
        let created_at: Option<f64> = row.get(5).map_err(|_| InvalidOwnerMetadata)?;
        let tie_count: i64 = row.get(6).map_err(|_| InvalidOwnerMetadata)?;
        if rows.next().map_err(|_| StorageUnavailable)?.is_some() {
            return Err(AmbiguousDurableIdentity);
        }
        let (
            Some(setting),
            Some(user_id),
            Some(username),
            Some(role),
            Some(earliest),
            Some(created_at),
        ) = (setting, user_id, username, role, earliest, created_at)
        else {
            return Err(MissingDurableIdentity);
        };
        // One coherent snapshot must still agree with the exact original
        // facts. Neither an equal display name nor an alternate setting can
        // stand in for the retained owner identity.
        if setting != user_id
            || user_id != facts.user_id()
            || username != facts.username()
            || role != facts.role()
        {
            return Err(RetainedIdentityChanged);
        }
        if role != "owner"
            || earliest.trim().is_empty()
            || earliest.chars().any(char::is_control)
            || !created_at.is_finite()
        {
            return Err(InvalidOwnerMetadata);
        }
        if tie_count != 1 {
            return Err(AmbiguousEarliestOwner);
        }
        if earliest != user_id {
            return Err(NotEarliestConfiguredOwner);
        }
        Ok(ExistingBootstrapObservation { facts })
    }
}

#[cfg(test)]
#[path = "earliest_owner_bootstrap_observation_tests.rs"]
mod tests;
