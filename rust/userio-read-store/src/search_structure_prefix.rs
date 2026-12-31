//! Rollback-only observation of the fresh ordinary search structure sequence.
//! No selected writable startup, persisted marker, corpus backfill or activation.
use super::{
    attachment_fts_base_schema::{
        attachment_cleanup_revision_structure::{
            stage_attachment_cleanup_revision_structure, AttachmentCleanupRevisionError,
        },
        stage_attachment_fts_base_schema, AttachmentFtsBaseError,
    },
    require_isolated,
    search_catalog_observation::{observe_search_catalogue, SearchCatalogueError},
    stage_relational_tables, SearchRelationalBaseError, TABLES,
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
    ExistingCatalogue(SearchCatalogueError),
    InvalidMarker,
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

    install_fresh_structure(tx, false)
}

fn install_fresh_structure(
    tx: &mut Transaction<'_>,
    initialize_marker: bool,
) -> Result<(), SearchStructureError> {
    stage_relational_tables(tx, &TABLES[..2]).map_err(SearchStructureError::Relational)?;
    if initialize_marker {
        // Fresh documents cannot inherit a completed corpus marker.
        match observed_marker(tx)? {
            None => {
                if tx.execute(include_str!("search_initial_marker.sql"), [])? != 1 {
                    return Err(SearchStructureError::InvalidMarker);
                }
            }
            Some(0) => {}
            _ => return Err(SearchStructureError::InvalidMarker),
        }
        if observed_marker(tx)? != Some(0) {
            return Err(SearchStructureError::InvalidMarker);
        }
    }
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

fn observed_marker(tx: &Transaction<'_>) -> Result<Option<u8>, SearchStructureError> {
    let mut statement =
        tx.prepare("SELECT value FROM main.search_index_state WHERE key='text_backfill_complete'")?;
    let mut rows = statement.query([])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let marker = match row.get_ref(0)? {
        rusqlite::types::ValueRef::Text(b"0") => 0,
        rusqlite::types::ValueRef::Text(b"1") => 1,
        _ => return Err(SearchStructureError::InvalidMarker),
    };
    if rows.next()?.is_some() {
        return Err(SearchStructureError::InvalidMarker);
    }
    Ok(Some(marker))
}

fn actual_initialize(tx: &mut Transaction<'_>) -> Result<(), SearchStructureError> {
    let existing: bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name='search_documents' COLLATE BINARY)",[],|r|r.get(0))?;
    if !existing {
        install_fresh_structure(tx, true)?;
    } else {
        // Existing legacy early return is accepted only with the exact full
        // catalogue. Missing attachment/schema repair stays refused, not
        // inferred from a table name or a persisted corpus marker.
        observe_search_catalogue(tx).map_err(SearchStructureError::ExistingCatalogue)?;
        if observed_marker(tx)?.is_none() {
            if tx.execute(include_str!("search_initial_marker.sql"), [])? != 1 {
                return Err(SearchStructureError::InvalidMarker);
            }
        }
    }
    let marker = observed_marker(tx)?.ok_or(SearchStructureError::InvalidMarker)?;
    let catalogue =
        observe_search_catalogue(tx).map_err(SearchStructureError::ExistingCatalogue)?;
    catalogue
        .recheck_for(tx)
        .map_err(SearchStructureError::ExistingCatalogue)?;
    if observed_marker(tx)? != Some(marker) || (!existing && marker != 0) {
        return Err(SearchStructureError::InvalidMarker);
    }
    Ok(())
}

/// Actual legacy constructor initialization, not text corpus backfill.
/// The private real migration scope owns its earlier normalization scalar;
/// ordinary isolated callers install and remove only their own temporary one.
pub(crate) fn stage_lexical_initialization(
    tx: &mut Transaction<'_>,
) -> Result<(), SearchStructureError> {
    require_isolated(tx).map_err(SearchStructureError::Relational)?;
    let prior_scalar:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_function_list WHERE name='userio_search_text' COLLATE NOCASE)",[],|r|r.get(0))?;
    let actual_owned = crate::migration_stage_scalar_owned(tx);
    if prior_scalar != actual_owned {
        return Err(SearchStructureError::ExistingScalarUnproved);
    }
    if !actual_owned {
        register_search_text_udf(tx)?;
    }
    let result = actual_initialize(tx);
    if !actual_owned {
        tx.remove_function("userio_search_text", 1)
            .map_err(SearchStructureError::ScalarCleanup)?;
    }
    result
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
