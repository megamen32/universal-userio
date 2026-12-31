//! Complete ordinary text-only selected ingress page. Exact existing or
//! first-contact conversations; attachment-bearing or stale MAX rows need
//! their separate canonical provider effect and never advance this cursor.
use super::*;
use std::collections::BTreeMap;
#[path = "configured_inbound_cursor.rs"]
mod cursor;
#[path = "configured_inbound_workspace.rs"]
mod workspace;
pub(in crate::configured_owner_principal) use cursor::SelectedPageCursor;
use cursor::{apply_cursor, prepare_cursor};
use workspace::{
    apply_contact, apply_conversation, apply_workspace, contact_state, conversation_state,
    event_state,
};

pub(in crate::configured_owner_principal) struct CompleteTextIngressRow<'a> {
    pub(in crate::configured_owner_principal) message: InboundMessageRow<'a>,
    pub(in crate::configured_owner_principal) sender_name: &'a str,
    pub(in crate::configured_owner_principal) conversation_title: &'a str,
    pub(in crate::configured_owner_principal) conversation_kind: &'a str,
}
/// Staged all ordinary text effects and cursor CAS in the same savepoint.
/// Durable completion additionally requires the actual active writer's commit
/// and exact post-commit readback; never returned as an external ACK.
pub(in crate::configured_owner_principal) struct StagedCompleteTextPage {
    rows: StagedMessageRows,
    cursor: cursor::CursorReadback,
}
impl StagedCompleteTextPage {
    pub(in crate::configured_owner_principal) fn counts(&self) -> (usize, usize, usize) {
        self.rows.counts()
    }
    pub(in crate::configured_owner_principal) fn cursor_readback(
        &self,
    ) -> (&str, Option<&str>, bool) {
        (
            &self.cursor.key,
            self.cursor.value.as_deref(),
            self.cursor.changed,
        )
    }
}
fn attachment_count(
    db: &Connection,
    owner: &str,
    source: &str,
    id: &str,
) -> Result<i64, InboundWriteError> {
    Ok(db.query_row("SELECT COUNT(*) FROM main.message_attachments WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND message_id=?3 COLLATE BINARY",params![owner,source,id],|r|r.get(0))?)
}
struct PageEvidence {
    rows: StagedMessageRows,
    messages: Vec<(String, String, MessageState, i64)>,
    conversations: BTreeMap<String, workspace::ConversationState>,
    events: Vec<(String, Option<workspace::EventState>)>,
    contacts: BTreeMap<String, Option<workspace::ContactState>>,
}
impl PageEvidence {
    fn counts(&self) -> (usize, usize, usize) {
        self.rows.counts()
    }
    fn recheck(
        &self,
        db: &Connection,
        owner: &str,
        account: SelectedIngressAccount<'_>,
    ) -> Result<(), InboundWriteError> {
        use InboundWriteError::Readback;
        let source = account.source();
        for (id, peer, state, attachments) in &self.messages {
            if message(db, owner, source, id)?.as_ref() != Some(state)
                || conversation(db, owner, account, peer)? != state.conversation
                || attachment_count(db, owner, source, id)? != *attachments
            {
                return Err(Readback);
            }
        }
        for (cid, state) in &self.conversations {
            if &conversation_state(db, owner, cid)? != state {
                return Err(Readback);
            }
        }
        for (id, event) in &self.events {
            if &event_state(db, owner, source, id)? != event {
                return Err(Readback);
            }
        }
        for (sender, state) in &self.contacts {
            if &contact_state(db, owner, source, sender)? != state {
                return Err(Readback);
            }
        }
        account_current(db, owner, account)?;
        Ok(())
    }
}
fn stage_complete_text_rows(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    rows: &[CompleteTextIngressRow<'_>],
    clock: &mut impl FnMut() -> Result<f64, InboundWriteError>,
) -> Result<PageEvidence, InboundWriteError> {
    use InboundWriteError::{Conflict, Readback, Scope, Unsupported};
    account_current(db, owner, account)?;
    let source = account.source();
    let mut ids = BTreeSet::new();
    let mut messages = Vec::new();
    let mut conversations = BTreeMap::new();
    let mut events = Vec::new();
    let mut contacts = BTreeMap::new();
    let mut receipt = StagedMessageRows {
        inserted: 0,
        existing: 0,
        metadata_changed: 0,
    };
    for row in rows {
        let msg = &row.message;
        if !ids.insert(msg.message_id) {
            return Err(Conflict);
        }
        if msg.attachments_present {
            return Err(Unsupported);
        }
        let prior_attachments = attachment_count(db, owner, source, msg.message_id)?;
        if matches!(account, SelectedIngressAccount::Max { .. }) && prior_attachments != 0 {
            return Err(Unsupported);
        }
        let now = clock()?;
        if !now.is_finite() {
            return Err(Scope);
        }
        let cid = ensure_first_contact(db, owner, account, msg, row.conversation_kind, now)?;
        let before = conversation_state(db, owner, &cid)?;
        let inserted_before = receipt.inserted;
        let outcome = apply_row(
            db,
            owner,
            account,
            msg,
            &mut receipt,
            BodyPolicy::LegacyOrdinary(now),
        )?;
        let inserted = receipt.inserted != inserted_before;
        let event = apply_workspace(db, owner, account, &cid, row, inserted, &before, clock)?;
        if !row.sender_name.is_empty() {
            let contact =
                apply_contact(db, owner, source, msg.sender, row.sender_name, now, false)?;
            contacts.insert(msg.sender.to_owned(), contact);
        }
        if matches!(account, SelectedIngressAccount::Max { .. })
            && !row.conversation_title.is_empty()
        {
            let contact_sender = format!("chat:{}:{}", account.account_ref(), msg.peer_id);
            let contact = apply_contact(
                db,
                owner,
                source,
                &contact_sender,
                row.conversation_title,
                now,
                true,
            )?;
            contacts.insert(contact_sender, contact);
        }
        let next = apply_conversation(
            db,
            owner,
            &cid,
            before,
            msg.sender,
            inserted || outcome.body_changed,
            now,
        )?;
        conversations.insert(cid, next);
        events.push((msg.message_id.to_owned(), event));
        messages.push((
            msg.message_id.to_owned(),
            msg.peer_id.to_owned(),
            outcome.state,
            prior_attachments,
        ));
    }
    let evidence = PageEvidence {
        rows: receipt,
        messages,
        conversations,
        events,
        contacts,
    };
    evidence.recheck(db, owner, account)?;
    Ok(evidence)
}
fn wall_time() -> Result<f64, InboundWriteError> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|v| v.as_secs_f64())
        .map_err(|_| InboundWriteError::Scope)
}

/// Actual private selected provider receipt invokes this with the held
/// activated writer transaction; the caller must commit before durable ACK.
pub(in crate::configured_owner_principal) fn stage_complete_text_page(
    tx: &mut Transaction<'_>,
    store: &ReadStore,
    owner: &VerifiedConfiguredOwner<'_>,
    account: SelectedIngressAccount<'_>,
    rows: &[CompleteTextIngressRow<'_>],
    cursor: SelectedPageCursor<'_>,
    after: impl FnOnce(&Connection) -> Result<(), InboundWriteError>,
) -> Result<StagedCompleteTextPage, InboundWriteError> {
    let selected = owner
        .current_identity(store)
        .map_err(|_| InboundWriteError::Scope)?;
    let query_only: bool = tx.query_row("PRAGMA query_only", [], |r| r.get(0))?;
    if tx.is_autocommit()
        || query_only
        || tx.is_readonly("main")?
        || lookup_owner_rows(tx).map_err(|_| InboundWriteError::Scope)? != *selected
    {
        return Err(InboundWriteError::Scope);
    }
    let phase = tx.savepoint()?;
    let cursor = prepare_cursor(&phase, selected.user_id(), account, cursor, rows)?;
    let result =
        stage_complete_text_rows(&phase, selected.user_id(), account, rows, &mut wall_time)?;
    after(&phase)?;
    if lookup_owner_rows(&phase).map_err(|_| InboundWriteError::Scope)? != *selected
        || owner
            .current_identity(store)
            .map_err(|_| InboundWriteError::Scope)?
            != selected
    {
        return Err(InboundWriteError::Scope);
    }
    account_current(&phase, selected.user_id(), account)?;
    let readback = apply_cursor(&phase, selected.user_id(), cursor, wall_time()?)?;
    result.recheck(&phase, selected.user_id(), account)?;
    if lookup_owner_rows(&phase).map_err(|_| InboundWriteError::Scope)? != *selected {
        return Err(InboundWriteError::Scope);
    }
    phase.commit()?;
    Ok(StagedCompleteTextPage {
        rows: result.rows,
        cursor: readback,
    })
}
#[cfg(test)]
#[path = "configured_inbound_page_tests.rs"]
mod tests;
