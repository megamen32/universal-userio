//! Read-only observation of the exact fixed search catalogue on an already
//! caller-owned isolated fictional transaction. No data/index readiness,
//! scalar certification, marker, writer authority or startup activation.
use super::{
    attachment_fts_base_schema::{
        attachment_cleanup_revision_structure::{
            validate_existing_cleanup_catalogue, AttachmentCleanupRevisionError,
        },
        validate_fts, AttachmentFtsBaseError,
    },
    require_isolated, validate, SearchRelationalBaseError, TABLES,
};
use crate::{
    contact_search_triggers::{validate_existing_contact_catalogue, ContactSearchTriggerError},
    search_document_base_schema::{self, SearchDocumentBaseError},
    search_message_triggers::{validate_existing_message_catalogue, SearchMessageTriggersError},
};
use rusqlite::Transaction;

#[derive(Debug)]
pub(crate) enum SearchCatalogueError {
    Relational(SearchRelationalBaseError),
    Document(SearchDocumentBaseError),
    Contact(ContactSearchTriggerError),
    Message(SearchMessageTriggersError),
    AttachmentFts(AttachmentFtsBaseError),
    AttachmentTriggers(AttachmentCleanupRevisionError),
    DifferentTransaction,
    SchemaChanged,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for SearchCatalogueError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Opaque structural observation, bound to the still-borrowed transaction.
/// It cannot certify any search corpus, scalar implementation or readiness.
pub(crate) struct SearchCatalogueObservation<'borrow, 'connection> {
    transaction: &'borrow Transaction<'connection>,
    schema_version: i64,
}

fn schema_version(tx: &Transaction<'_>) -> rusqlite::Result<i64> {
    tx.query_row("PRAGMA main.schema_version", [], |row| row.get(0))
}

pub(super) fn validate_existing_lexical_base(
    tx: &Transaction<'_>,
) -> Result<(), SearchCatalogueError> {
    use SearchCatalogueError::*;
    require_isolated(tx).map_err(Relational)?;
    verify_lexical_metadata(tx)
}

fn verify_lexical_metadata(tx: &Transaction<'_>) -> Result<(), SearchCatalogueError> {
    use SearchCatalogueError::*;
    for &(name, ddl, columns) in &TABLES[..2] {
        validate(tx, name, ddl, columns).map_err(Relational)?;
    }
    search_document_base_schema::validate(tx).map_err(Document)?;
    validate_existing_contact_catalogue(tx).map_err(Contact)?;
    validate_existing_message_catalogue(tx).map_err(Message)?;
    Ok(())
}

fn verify_metadata(tx: &Transaction<'_>) -> Result<(), SearchCatalogueError> {
    use SearchCatalogueError::*;
    validate_existing_lexical_base(tx)?;
    for &(name, ddl, columns) in &TABLES[2..] {
        validate(tx, name, ddl, columns).map_err(Relational)?;
    }
    validate_fts(tx).map_err(AttachmentFts)?;
    validate_existing_cleanup_catalogue(tx).map_err(AttachmentTriggers)?;
    Ok(())
}

/// Validate only the existing exact lexical relations/FTS/contact and message
/// invalidation triggers on the actual retained read-only snapshot.
pub(crate) fn validate_current_lexical_catalogue(
    tx: &Transaction<'_>,
) -> Result<(), SearchCatalogueError> {
    use SearchCatalogueError::*;
    if tx.is_autocommit() || !tx.is_readonly("main")? {
        return Err(DifferentTransaction);
    }
    let before = schema_version(tx)?;
    verify_lexical_metadata(tx)?;
    if before != schema_version(tx)? {
        return Err(SchemaChanged);
    }
    Ok(())
}

/// Existing authorized file extraction writes the retained text and its
/// revision key. On actual read-only snapshots, validate the fixed relations,
/// FTS and invalidation triggers before treating that cache as live evidence.
/// This neither invokes a migration nor certifies all indexed media.
pub(crate) fn validate_current_attachment_extraction_catalogue(
    tx: &Transaction<'_>,
) -> Result<(), SearchCatalogueError> {
    use SearchCatalogueError::*;
    if tx.is_autocommit() || !tx.is_readonly("main")? {
        return Err(DifferentTransaction);
    }
    let before = schema_version(tx)?;
    for &(name, ddl, columns) in &TABLES[2..] {
        validate(tx, name, ddl, columns).map_err(Relational)?;
    }
    validate_fts(tx).map_err(AttachmentFts)?;
    validate_existing_cleanup_catalogue(tx).map_err(AttachmentTriggers)?;
    if before != schema_version(tx)? {
        return Err(SchemaChanged);
    }
    Ok(())
}

/// Observe complete exact fixed catalogue metadata. No schema or rows are
/// changed; in particular this never calls the trigger installers or scalar.
pub(crate) fn observe_search_catalogue<'borrow, 'connection>(
    transaction: &'borrow Transaction<'connection>,
) -> Result<SearchCatalogueObservation<'borrow, 'connection>, SearchCatalogueError> {
    // Refuse a non-isolated transaction before inspecting its catalogue.
    require_isolated(transaction).map_err(SearchCatalogueError::Relational)?;
    let before = schema_version(transaction)?;
    verify_metadata(transaction)?;
    if before != schema_version(transaction)? {
        return Err(SearchCatalogueError::SchemaChanged);
    }
    Ok(SearchCatalogueObservation {
        transaction,
        schema_version: before,
    })
}

impl SearchCatalogueObservation<'_, '_> {
    /// Check same borrowed transaction and unchanged schema version, then
    /// re-verify every exact fixed catalogue object. Not a permission to
    /// write anything, and no positive data/index readiness assertion.
    pub(crate) fn recheck_for(
        &self,
        transaction: &Transaction<'_>,
    ) -> Result<(), SearchCatalogueError> {
        let observed = self.transaction as *const Transaction<'_> as *const ();
        let candidate = transaction as *const Transaction<'_> as *const ();
        if observed != candidate {
            return Err(SearchCatalogueError::DifferentTransaction);
        }
        // The borrow keeps the originating transaction alive; identity is
        // not an arbitrary supplied connection path, key or certificate.
        require_isolated(transaction).map_err(SearchCatalogueError::Relational)?;
        if self.schema_version != schema_version(transaction)? {
            return Err(SearchCatalogueError::SchemaChanged);
        }
        verify_metadata(transaction)?;
        if self.schema_version != schema_version(transaction)? {
            return Err(SearchCatalogueError::SchemaChanged);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "search_catalog_observation_tests.rs"]
mod tests;
