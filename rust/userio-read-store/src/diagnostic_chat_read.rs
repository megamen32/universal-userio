//! Read-only diagnostic chat envelope using the existing admitted owner and
//! ordinary header/draft projections. Never creates or answers a chat.
use super::super::{project_header, read_header};
use crate::{AdmittedOwner, ReadStore};
use rusqlite::{params, Transaction};
use serde_json::{json, Value};

#[path = "diagnostic_chat_rows.rs"]
mod rows;

/// Caller already checked the exact full ordinary GET principal and live read
/// capability from the same retained store. Missing and nonvirtual are alike.
pub(crate) fn diagnostic_read_in_snapshot(
    store: &ReadStore,
    snapshot: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    id: &str,
    now: f64,
) -> rusqlite::Result<Option<Value>> {
    if !std::ptr::eq(&store.connection, &**snapshot)
        || snapshot.is_autocommit()
        || !snapshot.is_readonly("main")?
        || !snapshot.query_row("PRAGMA query_only", [], |r| r.get::<_, bool>(0))?
        || !crate::owner_read_router::observed_direct_capabilities(snapshot, owner.user_id())
            .map_err(|_| rusqlite::Error::InvalidQuery)?
            .read()
        || !now.is_finite()
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let Some(virtual_rows) = rows::read_virtual_chat(snapshot, owner.user_id(), id)? else {
        return Ok(None);
    };
    // Legacy conversation() also expires old proposals. This strictly
    // read-only route neither runs that owner-wide effect nor misreports an
    // expired proposal in the diagnostic response. Wait for lifecycle if
    // the selected virtual chat has one requiring expiry.
    let cutoff = now - crate::draft_expiry_effect::DRAFT_RETENTION_SECONDS;
    if !cutoff.is_finite()
        || snapshot.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.drafts d
          WHERE d.user_id=?1 COLLATE BINARY AND d.conversation_id=?2 COLLATE BINARY
            AND d.status='proposed' AND d.created_at<=?3 AND NOT EXISTS (
             SELECT 1 FROM main.workspace_triage t WHERE t.user_id=d.user_id
                 AND t.selected_draft_id=d.id AND t.send_state IN ('sending','sent')))",
            params![owner.user_id(), id, cutoff],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let header = read_header(snapshot, owner, id).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let mut conversation =
        project_header(snapshot, owner, &header).map_err(|_| rusqlite::Error::InvalidQuery)?;
    let drafts = super::draft_details::read_all(snapshot, owner, id)
        .map_err(|_| rusqlite::Error::InvalidQuery)?
        .ok_or(rusqlite::Error::InvalidQuery)?;
    conversation
        .as_object_mut()
        .ok_or(rusqlite::Error::InvalidQuery)?
        .insert("drafts".into(), json!(drafts));
    // Legacy removes the nested message history; only one bounded raw
    // chronological tail is emitted. Actor_ref is opaque, never authority.
    Ok(Some(
        json!({"ok":true,"diagnostic":true,"actor_ref_is_authority":false,
       "title":virtual_rows.title,"actor_ref":virtual_rows.actor_ref,"conversation":conversation,
       "messages":virtual_rows.messages,"truncated":virtual_rows.truncated,"external_actions":0}),
    ))
}
