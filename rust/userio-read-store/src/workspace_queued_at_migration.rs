//! Exact later constructor queued_at metadata and blocked global backfill.
//! A retained configured read-only owner cannot authorize the legacy global
//! update across every owner. No row query, clock read, timestamp binding,
//! dispatch, marker or write activation occurs here.

use super::{flag_present, inspect_core, require_isolated_transaction, AdditiveFlagsError, Column};
use crate::{
    configured_owner_principal::earliest_owner_bootstrap_observation::ExistingBootstrapObservation,
    secretary_schema_migration::workspace_secretary_base_schema::validate_workspace,
};
use rusqlite::Transaction;

const ADD_QUEUED_AT: &str =
    "ALTER TABLE main.workspace_events ADD COLUMN queued_at REAL NOT NULL DEFAULT 0";
// Legacy statement is intentionally global, not an owner-filtered rewrite.
// No executor or template accessor exists until genuine global writer proof.
const BACKFILL_TEMPLATE: &str = "UPDATE main.workspace_events SET queued_at=?1";

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct QueuedAtMetadataStage {
    added: bool,
}
impl QueuedAtMetadataStage {
    pub(crate) fn added(&self) -> bool {
        self.added
    }
}

fn queued_at_present(columns: &[Column]) -> Result<bool, AdditiveFlagsError> {
    use AdditiveFlagsError::IncompatibleSchema;
    let Some(column) = columns
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case("queued_at"))
    else {
        return Ok(false);
    };
    if column.name != "queued_at"
        || !column.declared_type.trim().eq_ignore_ascii_case("REAL")
        || column.not_null != 1
        || column.primary_key != 0
        || column.hidden != 0
        || column.default_value.as_deref() != Some("0")
    {
        return Err(IncompatibleSchema);
    }
    Ok(true)
}

fn inspect(transaction: &Transaction<'_>) -> Result<bool, AdditiveFlagsError> {
    use AdditiveFlagsError::IncompatibleSchema;
    // Exact known base/flag/current table and index, no trigger or unexpected
    // declaration. Shared earlier validator now recognizes the exact append.
    validate_workspace(transaction).map_err(|_| IncompatibleSchema)?;
    let columns = inspect_core(transaction)?;
    if !flag_present(&columns, "reconciled")? || !flag_present(&columns, "eligible")? {
        return Err(IncompatibleSchema);
    }
    let present = queued_at_present(&columns)?;
    if columns.len() != 7 + usize::from(present) {
        return Err(IncompatibleSchema);
    }
    Ok(present)
}

/// Fixed metadata only on the already caller-owned fictional transaction.
/// The enclosing pending constructor owns whole rollback and must retain the
/// column-added fact; no newly-added default zero is a backfill completion.
pub(crate) fn stage_workspace_queued_at_metadata(
    transaction: &Transaction<'_>,
) -> Result<QueuedAtMetadataStage, AdditiveFlagsError> {
    require_isolated_transaction(transaction)?;
    let added = !inspect(transaction)?;
    if added {
        transaction
            .execute_batch(ADD_QUEUED_AT)
            .map_err(|_| AdditiveFlagsError::StorageUnavailable)?;
        if !inspect(transaction)? {
            return Err(AdditiveFlagsError::IncompatibleSchema);
        }
    }
    Ok(QueuedAtMetadataStage { added })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueueTimeBlocker {
    MissingGlobalWriterCustody,
    MissingAllOwnerQueueSnapshot,
    MissingSameTransactionProof,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueueTimeProposalError {
    MissingTimestamp,
    UnexpectedTimestamp,
    NonfiniteTimestamp,
}

/// Descriptive single sample only. The observed owner is context, never
/// evidence of authority over all other owners or a value to bind to SQL.
pub(crate) struct UncommittableGlobalQueueTime<'a> {
    pub(crate) observed_owner_id: &'a str,
    pub(crate) sampled_at: f64,
    pub(crate) blocked: [QueueTimeBlocker; 3],
}

/// Legacy samples the clock exactly once, and only after adding the
/// column. If it already exists, even default-zero rows are unchanged.
/// The sample here is supplied fictional metadata; no clock is read.
pub(crate) fn propose_global_queued_at_backfill<'a>(
    owner: &'a ExistingBootstrapObservation<'_>,
    stage: &QueuedAtMetadataStage,
    sample: Option<f64>,
) -> Result<Option<UncommittableGlobalQueueTime<'a>>, QueueTimeProposalError> {
    if !stage.added() {
        return if sample.is_none() {
            Ok(None)
        } else {
            Err(QueueTimeProposalError::UnexpectedTimestamp)
        };
    }
    let sampled_at = sample.ok_or(QueueTimeProposalError::MissingTimestamp)?;
    if !sampled_at.is_finite() {
        return Err(QueueTimeProposalError::NonfiniteTimestamp);
    }
    Ok(Some(UncommittableGlobalQueueTime {
        observed_owner_id: owner.configured_facts().user_id(),
        sampled_at,
        blocked: [
            QueueTimeBlocker::MissingGlobalWriterCustody,
            QueueTimeBlocker::MissingAllOwnerQueueSnapshot,
            QueueTimeBlocker::MissingSameTransactionProof,
        ],
    }))
}

#[cfg(test)]
#[path = "workspace_queued_at_migration_tests.rs"]
mod tests;
