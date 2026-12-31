//! SQLiteUserIOStore.delete_draft: direct existing local row removal only.
//! Not rejection, expiry, conversation deletion, receipt removal, send or
//! provider operation. The existing caller owns verified owner and selected
//! writable connection. No active public route or production invocation.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension, Transaction};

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
    let result = delete_draft_in_transaction(&tx, owner, draft_id)?;
    tx.commit()?;
    Ok(result)
}

pub(crate) fn delete_draft_in_transaction(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
) -> Result<bool, DraftDeleteStoreError> {
    let selected: Option<(String, String, String)> = tx
        .query_row(
            include_str!("draft_delete_store_select.sql"),
            params![owner.user_id(), draft_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((selected_owner, selected_id, status)) = selected else {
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
    let remains = tx
        .query_row(
            "SELECT 1 FROM main.drafts WHERE user_id=?1 AND id=?2",
            params![owner.user_id(), draft_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if remains {
        return Err(DraftDeleteStoreError::Changed);
    }
    Ok(true)
}
