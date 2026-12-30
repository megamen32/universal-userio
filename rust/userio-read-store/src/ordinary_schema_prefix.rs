//! Private rollback-only observation of the exact ordinary migration prefix.
//! The existing constructor order after _data_schema is index cleanup,
//! contact names, secretary jobs, then workspace policy. We do not have a
//! trusted writable startup/base/auth proof or the full following phases.
//! This accepts only one caller-owned isolated transaction, never opens a
//! database, advances a global marker, commits, or signals readiness.
use crate::{
    contact_names_schema_migration::{
        migrate_contact_names_schema, ContactNamesMigration, ContactNamesMigrationError,
    },
    secretary_schema_migration::{
        stage_secretary_schema, SecretaryMigrationError, SecretaryMigrationOutcome,
    },
    sqlite_index_overhead_migration::{
        stage_index_overhead_cleanup, IndexCleanupError, IndexCleanupStage,
    },
};
use rusqlite::Transaction;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OrdinaryPrefixBlocker {
    BaseAndWorkspacePolicyProofMissing,
}

/// Only emitted after a successful explicit rollback. These were staged
/// observations on a fictional transaction, not committed schema evidence
/// and not a completed startup receipt.
#[derive(Debug)]
pub(crate) struct OrdinaryPrefixBlocked {
    pub(crate) blocker: OrdinaryPrefixBlocker,
    pub(crate) index: IndexCleanupStage,
    pub(crate) contacts: ContactNamesMigration,
    pub(crate) secretary: SecretaryMigrationOutcome,
    pub(crate) unchanged_marker: i64,
}

#[derive(Debug)]
pub(crate) enum OrdinaryPrefixError {
    NotIsolatedTransaction,
    Storage(rusqlite::Error),
    Index(IndexCleanupError),
    Contacts(ContactNamesMigrationError),
    Secretary(SecretaryMigrationError),
    MarkerChanged,
    // Do not claim that any stage was rolled back if rollback itself failed.
    RollbackFailed(rusqlite::Error),
}

impl From<rusqlite::Error> for OrdinaryPrefixError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

struct PendingPrefix {
    index: IndexCleanupStage,
    contacts: ContactNamesMigration,
    secretary: SecretaryMigrationOutcome,
    marker: i64,
}

fn require_isolated(transaction: &Transaction<'_>) -> Result<(), OrdinaryPrefixError> {
    if transaction.is_autocommit() {
        return Err(OrdinaryPrefixError::NotIsolatedTransaction);
    }
    let mut statement = transaction.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(OrdinaryPrefixError::NotIsolatedTransaction);
    };
    if row.get::<_, String>(1)? != "main"
        || !row.get::<_, String>(2)?.is_empty()
        || rows.next()?.is_some()
    {
        return Err(OrdinaryPrefixError::NotIsolatedTransaction);
    }
    Ok(())
}

fn stage_prefix(transaction: &Transaction<'_>) -> Result<PendingPrefix, OrdinaryPrefixError> {
    // Refuse other connections before even the first index cleanup stage.
    require_isolated(transaction)?;
    let marker: i64 = transaction.query_row("PRAGMA main.user_version", [], |row| row.get(0))?;

    // Exact legacy constructor order. Index cleanup deliberately leaves its
    // marker pending. These helpers alone cannot certify _auth_schema,
    // _bootstrap_owner, _migrate_legacy, _data_schema or the next policy.
    let index = stage_index_overhead_cleanup(transaction).map_err(OrdinaryPrefixError::Index)?;
    let contacts =
        migrate_contact_names_schema(transaction).map_err(OrdinaryPrefixError::Contacts)?;
    let secretary = stage_secretary_schema(transaction).map_err(OrdinaryPrefixError::Secretary)?;

    let after: i64 = transaction.query_row("PRAGMA main.user_version", [], |row| row.get(0))?;
    if marker != after {
        return Err(OrdinaryPrefixError::MarkerChanged);
    }
    Ok(PendingPrefix {
        index,
        contacts,
        secretary,
        marker,
    })
}

/// The synthetic caller supplies its entire isolated transaction. Consume
/// it here so every staged change, including earlier phases on late failure,
/// is explicitly rolled back before returning. There is intentionally no
/// successful migration or commit variant; even a complete prefix is blocked
/// at the missing prior base/auth and following workspace-policy proof.
pub(crate) fn observe_ordinary_prefix(
    transaction: Transaction<'_>,
) -> Result<OrdinaryPrefixBlocked, OrdinaryPrefixError> {
    let staged = stage_prefix(&transaction);
    transaction
        .rollback()
        .map_err(OrdinaryPrefixError::RollbackFailed)?;
    let pending = staged?;
    Ok(OrdinaryPrefixBlocked {
        blocker: OrdinaryPrefixBlocker::BaseAndWorkspacePolicyProofMissing,
        index: pending.index,
        contacts: pending.contacts,
        secretary: pending.secretary,
        unchanged_marker: pending.marker,
    })
}

#[cfg(test)]
#[path = "ordinary_schema_prefix_tests.rs"]
mod tests;
