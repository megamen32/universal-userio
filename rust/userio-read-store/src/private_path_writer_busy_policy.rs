//! Same-connection initial legacy tuning only, behind the actual private
//! path and existing-owner checks. No journal transition, schema, writer
//! authority or readiness. The current path-scope contract requires the
//! original rollback header and absence of all sidecars.
use super::{
    ExistingOwnerPreflight, ExistingOwnerPreflightError, OwnerFacts, PrivateDeploymentPathWriter,
};
use crate::writer_connection_policy::select_busy_timeout;
use rusqlite::Connection;
use std::time::Duration;

#[derive(Debug, Eq, PartialEq)]
pub(in super::super) enum BusyPolicyError {
    Owner(ExistingOwnerPreflightError),
    StorageUnavailable,
    UnexpectedJournalMode,
    UnexpectedTimeout,
    ConfigurationChanged,
    OwnerChanged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super) enum BusyPolicyBlocker {
    MissingWalTransition,
    MissingSynchronousNormal,
    MissingWalAutocheckpoint,
    MissingJournalSizeLimit,
    MissingWriterActivation,
}

/// The initial connection policy is not the full legacy WAL policy. No
/// connection or identity accessor, no conversion to writer authority.
pub(in super::super) struct PendingRollbackPolicy {
    scope: PrivateDeploymentPathWriter,
    timeout_ms: i64,
    owner: OwnerFacts,
    header: [u8; 100],
}

fn current_timeout() -> i64 {
    // Only the existing nonsecret numeric process setting. Ill-formed
    // Unicode cannot form an integer and uses the legacy default.
    let raw = std::env::var_os("USERIO_SQLITE_BUSY_TIMEOUT_MS")
        .and_then(|value| value.into_string().ok());
    select_busy_timeout(raw.as_deref())
}

fn check_delete_journal(db: &Connection) -> Result<(), BusyPolicyError> {
    let mode: String = db
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .map_err(|_| BusyPolicyError::StorageUnavailable)?;
    if mode != "delete" {
        return Err(BusyPolicyError::UnexpectedJournalMode);
    }
    Ok(())
}

fn check_timeout(db: &Connection, selected: i64) -> Result<(), BusyPolicyError> {
    let actual: i64 = db
        .pragma_query_value(None, "busy_timeout", |r| r.get(0))
        .map_err(|_| BusyPolicyError::StorageUnavailable)?;
    if actual != selected {
        return Err(BusyPolicyError::UnexpectedTimeout);
    }
    Ok(())
}

fn apply_busy_timeout(db: &Connection, timeout_ms: i64) -> Result<(), BusyPolicyError> {
    // The path/header checks come first in the actual caller. Query the
    // existing rollback mode (no mutation) and refuse every other mode.
    check_delete_journal(db)?;
    let millis = u64::try_from(timeout_ms).map_err(|_| BusyPolicyError::UnexpectedTimeout)?;
    db.busy_timeout(Duration::from_millis(millis))
        .map_err(|_| BusyPolicyError::StorageUnavailable)?;
    check_timeout(db, timeout_ms)?;
    check_delete_journal(db)
}

impl PrivateDeploymentPathWriter {
    /// Consume the original scoped connection. A failed connection-local
    /// setting or recheck drops the connection instead of returning a
    /// partially configured candidate. Legacy requests WAL next; the
    /// original path scope explicitly cannot authorize that transition.
    pub(in super::super) fn configure_initial_busy_timeout(
        self,
    ) -> Result<PendingRollbackPolicy, BusyPolicyError> {
        let observation = self
            .observe_existing_owner()
            .map_err(BusyPolicyError::Owner)?;
        let timeout_ms = current_timeout();
        apply_busy_timeout(&self.connection, timeout_ms)?;
        observation.recheck().map_err(BusyPolicyError::Owner)?;
        if current_timeout() != timeout_ms {
            return Err(BusyPolicyError::ConfigurationChanged);
        }
        let ExistingOwnerPreflight {
            facts: owner,
            header,
            ..
        } = observation;
        Ok(PendingRollbackPolicy {
            scope: self,
            timeout_ms,
            owner,
            header,
        })
    }
}

impl PendingRollbackPolicy {
    pub(in super::super) fn missing(&self) -> [BusyPolicyBlocker; 5] {
        [
            BusyPolicyBlocker::MissingWalTransition,
            BusyPolicyBlocker::MissingSynchronousNormal,
            BusyPolicyBlocker::MissingWalAutocheckpoint,
            BusyPolicyBlocker::MissingJournalSizeLimit,
            BusyPolicyBlocker::MissingWriterActivation,
        ]
    }

    pub(in super::super) fn recheck(&self) -> Result<(), BusyPolicyError> {
        let observation = self
            .scope
            .observe_existing_owner()
            .map_err(BusyPolicyError::Owner)?;
        if observation.facts != self.owner || observation.header != self.header {
            return Err(BusyPolicyError::OwnerChanged);
        }
        if current_timeout() != self.timeout_ms {
            return Err(BusyPolicyError::ConfigurationChanged);
        }
        check_timeout(&self.scope.connection, self.timeout_ms)?;
        check_delete_journal(&self.scope.connection)?;
        observation.recheck().map_err(BusyPolicyError::Owner)
    }
}

#[path = "private_path_writer_wal_transition.rs"]
#[allow(dead_code)]
mod wal_transition;
#[cfg(feature = "audited-writer-sqlite")]
pub(crate) use wal_transition::audited_writer_sqlite_compiled_check;

#[cfg(test)]
#[path = "private_path_writer_busy_policy_tests.rs"]
mod tests;

#[cfg(feature = "audited-writer-sqlite")]
pub(crate) use wal_transition::rehearse_restored_writer_stage;

#[cfg(all(feature = "audited-writer-sqlite", feature = "raw-http-transport"))]
pub(crate) use wal_transition::{activate_restored_writer_stage, ActivatedPrimaryStage};
