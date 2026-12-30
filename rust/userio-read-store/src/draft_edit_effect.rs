//! Test-only, private disposable SQLite composition of existing draft edit and expiry.
//! No public constructor, production database or owner/expiry admission,
//! migration, provider/model, send or external acknowledgement. The caller
//! must supply both already verified exact draft and owner-wide expiry facts.

use crate::{
    draft_expiry_effect::{apply_existing_owner_expiry, AdmittedDraftExpiry, DraftExpiryError},
    AdmittedOwner,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use userio_core::draft_edit_transition::{
    plan_draft_edit_after_expiry, prepare_draft_edit_body, DraftEditError, DraftEditProjection,
    DraftEditSnapshot,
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
        // Legacy trim/required validation is before any expiry or lookup.
        let prepared = prepare_draft_edit_body(raw_body)?;
        let expiry = expiry.ok_or(DraftEditEffectError::MissingExpiryScope)?;
        if !expiry.matches_owner(admitted.owner) {
            return Err(DraftEditEffectError::ExpiryScopeMismatch);
        }
        let connection = &mut self.fixture.connection;
        require_isolated_memory(connection)?;
        // Existing expiry is a separate committed owner-wide transaction.
        // Its successful removal remains committed even if the later edit
        // is missing, not proposed, loses its CAS or fails commit.
        apply_existing_owner_expiry(connection, expiry, admitted.owner, now)
            .map_err(DraftEditEffectError::Expiry)?;

        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let selected: Option<(String, String, String)> = tx.query_row(
            "SELECT id,conversation_id,status FROM drafts WHERE user_id=?1 AND id=?2",
            params![admitted.owner.user_id(), admitted.draft_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).optional()?;
        let row = selected.as_ref().map(|(id, conversation_id, status)| DraftEditSnapshot {
            id,
            conversation_id,
            status,
        });
        let plan = plan_draft_edit_after_expiry(prepared, row)?;
        if plan.id() != admitted.draft_id {
            return Err(DraftEditEffectError::Plan(DraftEditError::DraftNotFound));
        }
        let changed = tx.execute(
            "UPDATE drafts SET body=?1 WHERE user_id=?2 AND id=?3 AND status=?4",
            params![plan.body(), admitted.owner.user_id(), plan.id(), plan.expected_status()],
        )?;
        if changed != 1 {
            return Err(DraftEditEffectError::Plan(DraftEditError::OnlyProposed));
        }
        // Never project an edit success before SQLite actually commits it.
        // Failed commit/statement/CAS drops the edit transaction; the prior
        // owner-wide expiry transaction is intentionally not rolled back.
        tx.commit()?;
        Ok(plan.project_observed_edit(changed)?)
    }
}

// Test-only standalone HTTP request/envelope glue; no actual router.
#[path = "draft_edit_patch.rs"]
mod patch;

#[cfg(test)]
#[path = "draft_edit_effect_tests.rs"]
mod tests;
