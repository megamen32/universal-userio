//! Fixed post-base ordinary message-history metadata migration from
//! store._data_schema. No provider lookup, row rewrite, authorization,
//! database opening, readiness, or runtime activation. The caller owns an
//! isolated synthetic transaction; this phase owns only a nested savepoint.

use super::{base_shape, ensure_read_column, MessageReadSchemaError, ReadColumnSpec};
use rusqlite::Transaction;

#[derive(Debug)]
pub(crate) enum MessageHistoryMetadataError {
    NotIsolatedTransaction,
    ExistingSchema(MessageReadSchemaError),
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for MessageHistoryMetadataError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

impl From<MessageReadSchemaError> for MessageHistoryMetadataError {
    fn from(error: MessageReadSchemaError) -> Self {
        Self::ExistingSchema(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MessageHistoryMetadataOutcome {
    pub(crate) added_columns: usize,
}

// Exactly the existing _data_schema columns. Do not mix in the later
// direction/sender_is_bot/provider_read/deleted_at migration or its index.
const HISTORY_COLUMNS: &[ReadColumnSpec] = &[
    (
        "edited_at",
        "REAL",
        0,
        None,
        "ALTER TABLE main.messages ADD COLUMN edited_at REAL",
    ),
    (
        "provider_reply_to",
        "TEXT",
        1,
        Some("''"),
        "ALTER TABLE main.messages ADD COLUMN provider_reply_to TEXT NOT NULL DEFAULT ''",
    ),
    (
        "provider_thread_id",
        "TEXT",
        1,
        Some("''"),
        "ALTER TABLE main.messages ADD COLUMN provider_thread_id TEXT NOT NULL DEFAULT ''",
    ),
];

fn require_isolated_transaction(
    transaction: &Transaction<'_>,
) -> Result<(), MessageHistoryMetadataError> {
    if crate::migration_stage_effect_matches(transaction) {
        return Ok(());
    }
    use MessageHistoryMetadataError::NotIsolatedTransaction;
    if transaction.is_autocommit() {
        return Err(NotIsolatedTransaction);
    }
    // Supplemental fixture guard, never a proof of writable authority.
    // This candidate cannot touch a file-backed or attached/temp schema.
    let mut statement = transaction.prepare("PRAGMA database_list")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Err(NotIsolatedTransaction);
    };
    let schema: String = row.get(1)?;
    let filename: String = row.get(2)?;
    if schema != "main" || !filename.is_empty() || rows.next()?.is_some() {
        return Err(NotIsolatedTransaction);
    }
    Ok(())
}

/// The legacy _data_schema adds these after the base table and before the
/// later read-schema additions. Reuse the exact base identity/row validator;
/// do not require or run that later migration. Existing current columns are
/// checked unchanged. Any malformed column or DDL failure rolls back only
/// this savepoint; the caller retains outer commit/rollback ownership.
pub(crate) fn migrate_message_history_metadata(
    transaction: &mut Transaction<'_>,
) -> Result<MessageHistoryMetadataOutcome, MessageHistoryMetadataError> {
    require_isolated_transaction(transaction)?;
    let phase = transaction.savepoint()?;
    base_shape(&phase)?;
    let mut added_columns = 0;
    for &spec in HISTORY_COLUMNS {
        if ensure_read_column(&phase, spec)? {
            added_columns += 1;
        }
    }
    phase.commit()?;
    Ok(MessageHistoryMetadataOutcome { added_columns })
}

#[cfg(test)]
#[path = "message_history_metadata_migration_tests.rs"]
mod tests;
