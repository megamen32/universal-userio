//! Direct SQLiteUserIOStore.update_draft transaction. Reuses the existing
//! owner-wide expiry effect and pure edit transition. No new expiry scope,
//! owner selection, send, approval, source proof, provider or public route.
use crate::{
    draft_expiry_effect::{apply_owner_expiry, AdmittedDraftExpiry, DraftExpiryError},
    AdmittedOwner,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use userio_core::draft_edit_transition::{
    plan_draft_edit_after_expiry, prepare_draft_edit_body, DraftEditError, DraftEditProjection,
    DraftEditSnapshot, PreparedDraftEditBody,
};

#[derive(Debug)]
pub(crate) enum DraftEditStoreError {
    Plan(DraftEditError),
    Expiry(DraftExpiryError),
    Storage(rusqlite::Error),
}

impl From<DraftEditError> for DraftEditStoreError {
    fn from(error: DraftEditError) -> Self {
        Self::Plan(error)
    }
}
impl From<rusqlite::Error> for DraftEditStoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Existing authorized owner/draft and already admitted owner-wide expiry
/// context, on the selected writable connection. Body validation precedes
/// expiry. Expiry is separately committed before the immediate edit; an
/// edit failure cannot undo the existing expiry lifecycle. Only body changes.
pub(crate) fn update_draft(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    expiry: &AdmittedDraftExpiry<'_>,
    draft_id: &str,
    raw_body: &str,
    now: f64,
) -> Result<DraftEditProjection, DraftEditStoreError> {
    let prepared = prepare_draft_edit_body(raw_body)?;
    apply_owner_expiry(connection, expiry, owner, now).map_err(DraftEditStoreError::Expiry)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = update_draft_in_transaction(&tx, owner, draft_id, prepared)?;
    tx.commit()?;
    Ok(result)
}

/// Existing edit effect in an already admitted caller-owned transaction.
/// The primary caller stages owner expiry inside this same transaction.
pub(crate) fn update_draft_in_transaction(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
    prepared: PreparedDraftEditBody,
) -> Result<DraftEditProjection, DraftEditStoreError> {
    let selected: Option<(String, String, String)> = tx
        .query_row(
            include_str!("draft_edit_store_select.sql"),
            params![owner.user_id(), draft_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let row = selected
        .as_ref()
        .map(|(id, conversation_id, status)| DraftEditSnapshot {
            id,
            conversation_id,
            status,
        });
    let plan = plan_draft_edit_after_expiry(prepared, row)?;
    if plan.id() != draft_id {
        return Err(DraftEditError::DraftNotFound.into());
    }
    let changed = tx.execute(
        include_str!("draft_edit_store_update.sql"),
        params![plan.body(), owner.user_id(), draft_id],
    )?;
    if changed != 1 {
        return Err(DraftEditError::OnlyProposed.into());
    }
    let projection = plan.project_observed_edit(changed)?;
    let observed:Option<(String,String,String,String,String)>=tx.query_row(
        "SELECT user_id,id,conversation_id,body,status FROM main.drafts WHERE user_id=?1 AND id=?2",
        params![owner.user_id(),draft_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?;
    if observed
        != Some((
            owner.user_id().to_owned(),
            projection.id.clone(),
            projection.conversation_id.clone(),
            projection.body.clone(),
            "proposed".to_owned(),
        ))
    {
        return Err(DraftEditError::OnlyProposed.into());
    }
    Ok(projection)
}
