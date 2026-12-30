//! SQLiteUserIOStore.delete_draft: direct existing local row removal only.
//! Not rejection, expiry, conversation deletion, receipt removal, send or
//! provider operation. The existing caller owns verified owner and selected
//! writable connection. No active public route or production invocation.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension};

#[derive(Debug)]
pub(crate) enum DraftDeleteStoreError {
    ImmutableReceipt,
    Changed,
    ScopeMismatch,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for DraftDeleteStoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Keep the legacy three immutable receipt states and exact conditional
/// deletion. Missing owner-scoped row is false, protected status is an
/// error, other legacy states remain eligible. Only this one table/row
/// removal occurs, no additional context/receipt cleanup is introduced.
pub(crate) fn delete_draft(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
) -> Result<bool, DraftDeleteStoreError> {
    let tx = connection.transaction()?;
    let selected: Option<(String, String, String)> = tx
        .query_row(
            include_str!("draft_delete_store_select.sql"),
            params![owner.user_id(), draft_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((selected_owner, selected_id, status)) = selected else {
        tx.commit()?;
        return Ok(false);
    };
    // Preserve the existing reviewed exact selected owner/raw ID guard.
    if selected_owner != owner.user_id() || selected_id != draft_id {
        return Err(DraftDeleteStoreError::ScopeMismatch);
    }
    if matches!(status.as_str(), "approved" | "sending" | "delivery_unknown") {
        return Err(DraftDeleteStoreError::ImmutableReceipt);
    }
    let changed = tx.execute(
        include_str!("draft_delete_store_delete.sql"),
        params![selected_owner, selected_id],
    )?;
    if changed != 1 {
        return Err(DraftDeleteStoreError::Changed);
    }
    tx.commit()?;
    Ok(true)
}
