//! Test-only, private disposable SQLite composition of existing draft edit and expiry.
//! No public constructor, production database or owner/expiry admission,
//! migration, provider/model, send or external acknowledgement. The caller
//! must supply both already verified exact draft and owner-wide expiry facts.

use crate::{
    draft_edit_store::{update_draft, DraftEditStoreError},
    draft_expiry_effect::{AdmittedDraftExpiry, DraftExpiryError},
    AdmittedOwner,
};
use rusqlite::{params, Connection};
use userio_core::draft_edit_transition::{
    prepare_draft_edit_body, DraftEditError, DraftEditProjection,
};

#[derive(Debug)]
enum DraftEditEffectError {
    Plan(DraftEditError),
    MissingExpiryScope,
    ExpiryScopeMismatch,
    NotIsolatedMemory,
    Expiry(DraftExpiryError),
    Storage(rusqlite::Error),
}

impl From<DraftEditError> for DraftEditEffectError {
    fn from(error: DraftEditError) -> Self {
        Self::Plan(error)
    }
}
impl From<rusqlite::Error> for DraftEditEffectError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Selection supplied by the existing verified owner boundary, not by an
/// unverified request. Only synthetic tests may construct this private fact.
struct AdmittedDraftEdit<'a> {
    owner: &'a AdmittedOwner<'a>,
    draft_id: &'a str,
}

/// Own a fresh SQLite private :memory: fixture. A blank database_list
/// filename alone does not distinguish an ordinary temporary database or
/// shared-cache memory URI. There is deliberately no conversion from an
/// arbitrary Connection, and the containing module exists only for tests.
struct DisposableDraftFixture {
    connection: Connection,
}

impl DisposableDraftFixture {
    fn new() -> rusqlite::Result<Self> {
        Ok(Self {
            connection: Connection::open_in_memory()?,
        })
    }
}

struct DraftEditEffect<'a> {
    fixture: &'a mut DisposableDraftFixture,
}

fn require_isolated_memory(connection: &Connection) -> Result<(), DraftEditEffectError> {
    // A temp table could shadow the unqualified queries in the existing
    // expiry/edit. Reject even an empty temp/attached schema. This check is
    // supplemental to fixture ownership, not a way to admit a connection.
    let mut statement = connection.prepare("PRAGMA database_list")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, String>(1)?, row.get::<_, String>(2)?))
    })?;
    let mut saw_main = false;
    for row in rows {
        let (name, file) = row?;
        if saw_main || name != "main" || !file.is_empty() {
            return Err(DraftEditEffectError::NotIsolatedMemory);
        }
        saw_main = true;
    }
    if !saw_main {
        return Err(DraftEditEffectError::NotIsolatedMemory);
    }
    Ok(())
}

impl DraftEditEffect<'_> {
    fn apply(
        &mut self,
        admitted: &AdmittedDraftEdit<'_>,
        expiry: Option<&AdmittedDraftExpiry<'_>>,
        raw_body: &str,
        now: f64,
    ) -> Result<DraftEditProjection, DraftEditEffectError> {
        // Fixture safety and original validation order remain unchanged.
        prepare_draft_edit_body(raw_body)?;
        let expiry = expiry.ok_or(DraftEditEffectError::MissingExpiryScope)?;
        if !expiry.matches_owner(admitted.owner) {
            return Err(DraftEditEffectError::ExpiryScopeMismatch);
        }
        let connection = &mut self.fixture.connection;
        require_isolated_memory(connection)?;
        // Execute the actual translated store transaction, not duplicate it
        // in a test-only implementation.
        update_draft(
            connection,
            admitted.owner,
            expiry,
            admitted.draft_id,
            raw_body,
            now,
        )
        .map_err(|error| match error {
            DraftEditStoreError::Plan(error) => DraftEditEffectError::Plan(error),
            DraftEditStoreError::Expiry(error) => DraftEditEffectError::Expiry(error),
            DraftEditStoreError::Storage(error) => DraftEditEffectError::Storage(error),
        })
    }
}

// Test-only standalone HTTP request/envelope glue; no actual router.
#[path = "draft_edit_patch.rs"]
mod patch;

#[cfg(test)]
#[path = "draft_edit_effect_tests.rs"]
mod tests;
