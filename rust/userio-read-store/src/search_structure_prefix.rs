//! Rollback-only observation of the fresh ordinary search structure sequence.
//! No selected writable startup, persisted marker, corpus backfill or activation.
use super::{
    attachment_fts_base_schema::{
        attachment_cleanup_revision_structure::{
            stage_attachment_cleanup_revision_structure, AttachmentCleanupRevisionError,
        },
        stage_attachment_fts_base_schema, AttachmentFtsBaseError,
    },
    require_isolated, stage_relational_tables, SearchRelationalBaseError, TABLES,
};
use crate::{
    contact_search_triggers::{stage_contact_search_triggers, ContactSearchTriggerError},
    search_document_base_schema::{create_search_document_base, SearchDocumentBaseError},
    search_message_triggers::{stage_search_message_triggers, SearchMessageTriggersError},
    search_text_udf::register_search_text_udf,
};
use rusqlite::Transaction;

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SearchStructureBlocked {
    BaseAndBackfillMarkerProofMissing,
}

#[derive(Debug)]
pub(crate) enum SearchStructureError {
    ExistingStructureUnproved,
    ExistingScalarUnproved,
    Storage(rusqlite::Error),
    Relational(SearchRelationalBaseError),
    Document(SearchDocumentBaseError),
    Contact(ContactSearchTriggerError),
    Message(SearchMessageTriggersError),
    AttachmentFts(AttachmentFtsBaseError),
    AttachmentTriggers(AttachmentCleanupRevisionError),
    ScalarCleanup(rusqlite::Error),
    RollbackFailed(rusqlite::Error),
}

impl From<rusqlite::Error> for SearchStructureError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

fn stage_structure(
    tx: &mut Transaction<'_>,
    registered: &mut bool,
) -> Result<(), SearchStructureError> {
    require_isolated(tx).map_err(SearchStructureError::Relational)?;
    // The existing-document early return in legacy requires an actual full
    // ready/marker proof. Do not repair or reinterpret that path.
    let prior: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name='search_documents' COLLATE BINARY)",
        [],
        |row| row.get(0),
    )?;
    if prior {
        return Err(SearchStructureError::ExistingStructureUnproved);
    }
    // Function registration is connection-local, not rolled back with SQL.
    // Refuse to replace any prior registration; own and remove only ours.
    let prior_scalar: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_function_list WHERE name='userio_search_text' COLLATE NOCASE)",
        [],
        |row| row.get(0),
    )?;
    if prior_scalar {
        return Err(SearchStructureError::ExistingScalarUnproved);
    }
    register_search_text_udf(tx)?;
    *registered = true;

    // Legacy _initialize_search creates profiles/state, writes its initial
    // marker, then documents, contact triggers and message triggers. Omit
    // the unproved marker write, but retain the exact structural order.
    stage_relational_tables(tx, &TABLES[..2]).map_err(SearchStructureError::Relational)?;
    create_search_document_base(tx).map_err(SearchStructureError::Document)?;
    stage_contact_search_triggers(tx).map_err(SearchStructureError::Contact)?;
    stage_search_message_triggers(tx).map_err(SearchStructureError::Message)?;
    // Legacy initialize_search appends attachment tables, FTS and triggers.
    stage_relational_tables(tx, &TABLES[2..]).map_err(SearchStructureError::Relational)?;
    stage_attachment_fts_base_schema(tx).map_err(SearchStructureError::AttachmentFts)?;
    stage_attachment_cleanup_revision_structure(tx)
        .map_err(SearchStructureError::AttachmentTriggers)?;
    Ok(())
}

/// Stage only the exact fresh structure inside a larger pending transaction.
/// No scalar remains installed on success; on failure the enclosing caller
/// must roll back. Never replace/remove a pre-existing registration.
pub(crate) fn stage_search_structure_without_scalar(
    transaction: &mut Transaction<'_>,
) -> Result<(), SearchStructureError> {
    let mut registered = false;
    let staged = stage_structure(transaction, &mut registered);
    if registered {
        transaction
            .remove_function("userio_search_text", 1)
            .map_err(SearchStructureError::ScalarCleanup)?;
    }
    staged
}

/// Consume the caller-owned fictional transaction, always roll it back and
/// remove only the scalar registered here. No success-as-ready variant exists.
pub(crate) fn observe_search_structure_prefix(
    mut transaction: Transaction<'_>,
) -> Result<SearchStructureBlocked, SearchStructureError> {
    let mut registered = false;
    let staged = stage_structure(&mut transaction, &mut registered);
    let cleanup = if registered {
        transaction.remove_function("userio_search_text", 1)
    } else {
        Ok(())
    };
    transaction
        .rollback()
        .map_err(SearchStructureError::RollbackFailed)?;
    cleanup.map_err(SearchStructureError::ScalarCleanup)?;
    staged?;
    Ok(SearchStructureBlocked::BaseAndBackfillMarkerProofMissing)
}

#[cfg(test)]
#[path = "search_structure_prefix_tests.rs"]
mod tests;
