//! Complete ordinary text-only selected ingress page. Exact existing or
//! first-contact conversations and exact ordinary MAX attachment metadata;
//! enriched/unsupported attachment branches refuse before cursor.
use super::*;
use std::collections::BTreeMap;
#[path = "configured_inbound_attachment.rs"]
mod attachments;
pub(in crate::configured_owner_principal) use attachments::{MaxIngressAttachment,vk_native_media_url};
use attachments::{
    apply_attachment_page, prepare_attachment_page, verify_attachment_page, AttachmentState,
};
#[path = "configured_inbound_cursor.rs"]
mod cursor;
#[path = "configured_inbound_listener_queue.rs"]
mod listener_queue;
#[path = "configured_inbound_workspace.rs"]
mod workspace;
pub(in crate::configured_owner_principal) use cursor::SelectedPageCursor;
use cursor::{apply_cursor, prepare_cursor, verify_cursor_readback};
use listener_queue::{
    initialize_listener_queue, stage_listener_event, verify_listener_event, ListenerEvent,
};
use workspace::{
    apply_contact, apply_conversation, apply_workspace, contact_state, conversation_state,
    event_state,
};

pub(in crate::configured_owner_principal) struct CompleteTextIngressRow<'a> {
    pub(in crate::configured_owner_principal) message: InboundMessageRow<'a>,
    pub(in crate::configured_owner_principal) sender_name: &'a str,
    pub(in crate::configured_owner_principal) conversation_title: &'a str,
    pub(in crate::configured_owner_principal) conversation_kind: &'a str,
    pub(in crate::configured_owner_principal) attachments: &'a [MaxIngressAttachment<'a>],
}
/// Retain the exact selected identities and the same Connection address.
/// Addresses are compared only, never dereferenced or used as authority.
struct ReceiptScope {
    writer: usize,
    reader: usize,
    owner_proof: usize,
    owner: String,
    username: String,
    role: String,
    account: String,
    provider: String,
    source: String,
    credential_reference: String,
    peer: Option<String>,
    provider_own_user: Option<String>,
}
impl ReceiptScope {
    fn capture(
        db: &Connection,
        store: &ReadStore,
        owner: &VerifiedConfiguredOwner<'_>,
        selected: &crate::configured_owner_principal::ConfiguredOwnerFacts,
        account: SelectedIngressAccount<'_>,
    ) -> Self {
        Self {
            writer: db as *const Connection as usize,
            reader: store as *const ReadStore as usize,
            owner_proof: owner as *const _ as usize,
            owner: selected.user_id().to_owned(),
            username: selected.username().to_owned(),
            role: selected.role().to_owned(),
            account: account.account_ref().to_owned(),
            provider: account.provider().to_owned(),
            source: account.source().to_owned(),
            credential_reference: account.credential_ref().to_owned(),
            peer: match account {
                SelectedIngressAccount::Max { peer_id, .. } | SelectedIngressAccount::Vk{peer_id,..} | SelectedIngressAccount::Yandex{peer_id,..} => Some(peer_id.to_owned()),
                SelectedIngressAccount::Gmail { .. } | SelectedIngressAccount::Matrix { .. } | SelectedIngressAccount::Sms => {
                    None
                }
            },
            provider_own_user: match account {
                SelectedIngressAccount::Matrix { own_user, .. } => Some(own_user.to_owned()),
                SelectedIngressAccount::Yandex{own_guid,..}=>Some(own_guid.to_owned()),
                _ => None,
            },
        }
    }
    fn matches(
        &self,
        db: &Connection,
        store: &ReadStore,
        owner: &VerifiedConfiguredOwner<'_>,
        selected: &crate::configured_owner_principal::ConfiguredOwnerFacts,
        account: SelectedIngressAccount<'_>,
    ) -> bool {
        self.writer == db as *const Connection as usize
            && self.reader == store as *const ReadStore as usize
            && self.owner_proof == owner as *const _ as usize
            && self.owner == selected.user_id()
            && self.username == selected.username()
            && self.role == selected.role()
            && self.account == account.account_ref()
            && self.provider == account.provider()
            && self.source == account.source()
            && self.credential_reference == account.credential_ref()
            && self.peer.as_deref()
                == match account {
                    SelectedIngressAccount::Max { peer_id, .. } | SelectedIngressAccount::Vk{peer_id,..} | SelectedIngressAccount::Yandex{peer_id,..} => Some(peer_id),
                    SelectedIngressAccount::Gmail { .. }
                    | SelectedIngressAccount::Matrix { .. } | SelectedIngressAccount::Sms => None,
                }
            && self.provider_own_user.as_deref()
                == match account {
                    SelectedIngressAccount::Matrix { own_user, .. } => Some(own_user),
                    SelectedIngressAccount::Yandex{own_guid,..}=>Some(own_guid),
                    _ => None,
                }
    }
}
/// Staged all ordinary text effects and cursor CAS in the same savepoint.
/// Durable completion additionally requires the actual active writer's commit
/// and exact post-commit readback; never returned as an external ACK.
pub(in crate::configured_owner_principal) struct StagedCompleteTextPage {
    evidence: PageEvidence,
    cursor: cursor::CursorReadback,
    scope: ReceiptScope,
}
impl StagedCompleteTextPage {
    pub(in crate::configured_owner_principal) fn counts(&self) -> (usize, usize, usize) {
        self.evidence.rows.counts()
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

    /// Consume the staged receipt only after the actual retained writer has
    /// committed. Re-read all persisted effects in coherent snapshots on both
    /// original writer and selected readonly reader. Callback gets only the
    /// selected readonly connection, before its snapshot (no nested tx).
    pub(in crate::configured_owner_principal) fn verify_committed(
        self,
        db: &Connection,
        store: &ReadStore,
        owner: &VerifiedConfiguredOwner<'_>,
        account: SelectedIngressAccount<'_>,
        after: impl FnOnce(&Connection) -> Result<(), InboundWriteError>,
    ) -> Result<DurableTextPageReceipt, InboundWriteError> {
        use InboundWriteError::Scope;
        let selected = owner.current_identity(store).map_err(|_| Scope)?;
        let query_only: bool = db.query_row("PRAGMA query_only", [], |r| r.get(0))?;
        if !self.scope.matches(db, store, owner, selected, account)
            || !db.is_autocommit()
            || !store.connection.is_autocommit()
            || query_only
            || db.is_readonly("main")?
        {
            return Err(Scope);
        }
        after(&store.connection)?;
        if !db.is_autocommit() || !store.connection.is_autocommit() {
            return Err(Scope);
        }
        let writer_snapshot = db.unchecked_transaction()?;
        let reader_snapshot = store.connection.unchecked_transaction()?;
        if owner
            .observe_current_writer_identity(&writer_snapshot)
            .map_err(|_| Scope)?
            != *selected
            || owner.current_identity(store).map_err(|_| Scope)? != selected
        {
            return Err(Scope);
        }
        self.evidence
            .recheck(&writer_snapshot, selected.user_id(), account)?;
        verify_cursor_readback(&writer_snapshot, selected.user_id(), &self.cursor)?;
        self.evidence
            .recheck(&reader_snapshot, selected.user_id(), account)?;
        verify_cursor_readback(&reader_snapshot, selected.user_id(), &self.cursor)?;
        reader_snapshot.rollback()?;
        writer_snapshot.rollback()?;
        Ok(DurableTextPageReceipt {
            rows: self.evidence.rows,
            cursor: self.cursor,
        })
    }
}
/// Private outcome counts from proven committed storage; never contains the
/// retained message bodies, selected credentials, or a transport ACK grant.
pub(in crate::configured_owner_principal) struct DurableTextPageReceipt {
    rows: StagedMessageRows,
    cursor: cursor::CursorReadback,
}
impl DurableTextPageReceipt {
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
struct PageEvidence {
    rows: StagedMessageRows,
    messages: Vec<(String, String, MessageState, Vec<AttachmentState>)>,
    conversations: BTreeMap<String, workspace::ConversationState>,
    events: Vec<(String, Option<workspace::EventState>)>,
    contacts: BTreeMap<String, Option<workspace::ContactState>>,
    listeners: Vec<(String, Option<ListenerEvent>)>,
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
            {
                return Err(Readback);
            }
            verify_attachment_page(db, owner, source, id, attachments)?;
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
        for (id, event) in &self.listeners {
            verify_listener_event(db, owner, account, id, event)?;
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
/// Persist only the original observed gateway receipt candidate on its
/// exact outgoing native row. It is not approval, draft reconciliation or
/// a resend; the existing read projection still requires an approved draft.
fn stage_sms_history_receipt(db:&Connection,owner:&str,row:&InboundMessageRow<'_>,state:&mut MessageState,observed:&str)->Result<bool,InboundWriteError>{
    use InboundWriteError::{Conflict,Readback,Scope};
    if state.direction!=row.direction || state.sender!=row.sender || state.body!=row.body {
        return Err(Scope);
    }
    if observed.is_empty(){return Ok(false);}
    if row.direction!="outgoing"{return Err(Scope);}
    if !state.outbox_receipt.is_empty(){
        if state.outbox_receipt==observed{return Ok(false);}
        // Never replace another retained original receipt with a new claim.
        return Err(Conflict);
    }
    if db.execute("UPDATE main.messages SET outbox_receipt=?1 WHERE user_id=?2 COLLATE BINARY AND source='sms' COLLATE BINARY AND message_id=?3 COLLATE BINARY AND conversation_id=?4 COLLATE BINARY AND direction='outgoing' AND sender=?5 COLLATE BINARY AND body=?6 AND (outbox_receipt IS NULL OR outbox_receipt='')",params![observed,owner,row.message_id,state.conversation,row.sender,row.body])?!=1{
        return Err(Conflict);
    }
    state.outbox_receipt=observed.to_owned();
    if message(db,owner,"sms",row.message_id)?.as_ref()!=Some(&*state){return Err(Readback);}
    Ok(true)
}
fn stage_complete_text_rows(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    rows: &[CompleteTextIngressRow<'_>],
    clock: &mut impl FnMut() -> Result<f64, InboundWriteError>,
) -> Result<PageEvidence, InboundWriteError> {
    stage_complete_text_rows_with_sms(db,owner,account,rows,clock,None)
}
fn stage_complete_text_rows_with_sms(
    db:&Connection,owner:&str,account:SelectedIngressAccount<'_>,
    rows:&[CompleteTextIngressRow<'_>],
    clock:&mut impl FnMut()->Result<f64,InboundWriteError>,
    sms:Option<&[userio_core::sms_native_history::SmsHistoryRow<'_>]>,
)->Result<PageEvidence,InboundWriteError>{
    use InboundWriteError::{Conflict, Readback, Scope, Unsupported};
    if matches!(account,SelectedIngressAccount::Sms)!=sms.is_some() || sms.is_some_and(|v|v.len()!=rows.len()){return Err(Scope);}
    account_current(db, owner, account)?;
    let source = account.source();
    // Matrix replacements project under the original local event ID.
    // Apply each observed event in order, while retaining only the final
    // exact persisted state of each ID for page/commit readback. Other
    // providers' duplicate local IDs remain a hard conflict.
    let matrix_sequence = matches!(account, SelectedIngressAccount::Matrix { .. });
    let mut ids = BTreeMap::new();
    let mut messages = Vec::new();
    let mut conversations = BTreeMap::new();
    let mut events = Vec::new();
    let mut contacts = BTreeMap::new();
    let mut listeners = Vec::new();
    if !rows.is_empty() {
        initialize_listener_queue(db)?;
    }
    let mut receipt = StagedMessageRows {
        inserted: 0,
        existing: 0,
        metadata_changed: 0,
    };
    for (ordinal,row) in rows.iter().enumerate() {
        let msg = &row.message;
        let sms_row=sms.and_then(|v|v.get(ordinal));
        if let Some(actual)=sms_row {
            if actual.message_id!=msg.message_id || actual.sender!=msg.sender || actual.sender!=msg.peer_id ||
                actual.body!=msg.body || actual.direction!=msg.direction || actual.received_at!=msg.received_at ||
                actual.provider_read!=msg.provider_read || actual.reconciliation!=msg.reconciliation {
                return Err(Scope);
            }
        }
        let previous = ids.get(msg.message_id).copied();
        if previous.is_some() && !matrix_sequence {
            return Err(Conflict);
        }
        let index = previous.unwrap_or(messages.len());
        if previous.is_none() {
            ids.insert(msg.message_id, index);
        }
        let now = clock()?;
        if !now.is_finite() {
            return Err(Scope);
        }
        let cid = ensure_first_contact(db, owner, account, msg, row.conversation_kind, now)?;
        let before = conversation_state(db, owner, &cid)?;
        let attachment_plan = prepare_attachment_page(db, owner, account, &cid, row)?;
        let inserted_before = receipt.inserted;
        let mut outcome = apply_row(
            db,
            owner,
            account,
            msg,
            &mut receipt,
            if matches!(account,SelectedIngressAccount::Sms){BodyPolicy::SmsObservedHistory}else if matches!(account,SelectedIngressAccount::Vk{..}){BodyPolicy::VkObservedHistory}else if matches!(account,SelectedIngressAccount::Yandex{..}){BodyPolicy::RequireUnchanged}else{BodyPolicy::LegacyOrdinary(now)},
        )?;
        if let Some(observed)=sms_row {
            if stage_sms_history_receipt(db,owner,msg,&mut outcome.state,observed.outbox_receipt)? {
                receipt.metadata_changed+=1;
            }
        }
        if matches!(account,SelectedIngressAccount::Sms) && msg.provider_read==Some(true) && outcome.state.seen_at.is_none() {
            if db.execute("UPDATE main.messages SET seen_at=?1 WHERE user_id=?2 COLLATE BINARY AND source='sms' COLLATE BINARY AND message_id=?3 COLLATE BINARY AND conversation_id=?4 COLLATE BINARY AND seen_at IS NULL",params![msg.received_at,owner,msg.message_id,cid])?!=1{return Err(Conflict);}
            outcome.state.seen_at=Some(msg.received_at);
        }
        let inserted = receipt.inserted != inserted_before;
        let listener = (
            msg.message_id.to_owned(),
            stage_listener_event(db, owner, account, &cid, msg, inserted, now)?,
        );
        let event = apply_workspace(db, owner, account, &cid, row, inserted, &before, clock)?;
        if !row.sender_name.is_empty() {
            let contact =
                apply_contact(db, owner, source, msg.sender, row.sender_name, now, false)?;
            contacts.insert(msg.sender.to_owned(), contact);
        }
        if matches!(account, SelectedIngressAccount::Max { .. } | SelectedIngressAccount::Vk{..} | SelectedIngressAccount::Yandex{..})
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
        let persisted_attachments =
            apply_attachment_page(db, owner, account, &cid, msg.message_id, attachment_plan)?;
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
        let event = (msg.message_id.to_owned(), event);
        let message = (
            msg.message_id.to_owned(),
            msg.peer_id.to_owned(),
            outcome.state,
            persisted_attachments,
        );
        if previous.is_some() {
            messages[index] = message;
            events[index] = event;
            listeners[index] = listener;
        } else {
            messages.push(message);
            events.push(event);
            listeners.push(listener);
        }
    }
    let evidence = PageEvidence {
        rows: receipt,
        messages,
        conversations,
        events,
        contacts,
        listeners,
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
        || owner
            .observe_current_writer_identity(tx)
            .map_err(|_| InboundWriteError::Scope)?
            != *selected
    {
        return Err(InboundWriteError::Scope);
    }
    let scope = ReceiptScope::capture(&**tx, store, owner, selected, account);
    let phase = tx.savepoint()?;
    let sms=match cursor {
        SelectedPageCursor::Sms{prior,page}=>Some(page.ordinary_selection(prior).map_err(|_|InboundWriteError::Scope)?),
        _=>None,
    };
    let cursor = prepare_cursor(&phase, selected.user_id(), account, cursor, rows)?;
    let result=stage_complete_text_rows_with_sms(&phase,selected.user_id(),account,rows,&mut wall_time,sms.as_ref().map(|v|v.rows.as_slice()))?;
    after(&phase)?;
    if owner
        .observe_current_writer_identity(&phase)
        .map_err(|_| InboundWriteError::Scope)?
        != *selected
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
    if owner
        .observe_current_writer_identity(&phase)
        .map_err(|_| InboundWriteError::Scope)?
        != *selected
    {
        return Err(InboundWriteError::Scope);
    }
    phase.commit()?;
    Ok(StagedCompleteTextPage {
        evidence: result,
        cursor: readback,
        scope,
    })
}
#[cfg(test)]
#[path = "configured_inbound_page_tests.rs"]
mod tests;
