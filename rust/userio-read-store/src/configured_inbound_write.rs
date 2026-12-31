//! Actual ordinary message-row writes for a selected connected MAX/Gmail
//! account and exact already-persisted conversation on a held writer
//! transaction. Never a completed ingress/page ACK: conversation policy,
//! attachment and workspace effects remain separate. No cursor update here.
use super::VerifiedConfiguredOwner;
use crate::{
    inbound_message_mutation_source::{
        metadata_merge::{
            propose_ordinary_metadata_merge_for_owner, IncomingMetadata, MessageMergeScope,
            MessageMetadata, MetadataUpdateCandidate, PriorMetadata, SummaryComparison,
        },
        INSERT_MESSAGE, UPDATE_MESSAGE_METADATA,
    },
    ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::collections::BTreeSet;

#[derive(Debug)]
pub(crate) enum InboundWriteError {
    Storage(rusqlite::Error),
    Scope,
    Conflict,
    Unsupported,
    Readback,
}
impl From<rusqlite::Error> for InboundWriteError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Private provider modules pass their retained, rechecked account row.
/// This is not a provider credential, selected writer or grant.
#[derive(Clone, Copy)]
pub(super) enum SelectedIngressAccount<'a> {
    Max {
        account_ref: &'a str,
        credential_ref: &'a str,
        peer_id: &'a str,
    },
    Gmail {
        account_ref: &'a str,
        credential_ref: &'a str,
    },
    Matrix {
        account_ref: &'a str,
        credential_ref: &'a str,
        own_user: &'a str,
    },
    Sms,
    Vk{account_ref:&'a str,credential_ref:&'a str,peer_id:&'a str},
    Yandex{account_ref:&'a str,credential_ref:&'a str,peer_id:&'a str,own_guid:&'a str},
}
impl SelectedIngressAccount<'_> {
    fn account_ref(&self) -> &str {
        match self {
            Self::Max { account_ref, .. }
            | Self::Gmail { account_ref, .. }
            | Self::Matrix { account_ref, .. } | Self::Vk{account_ref,..} | Self::Yandex{account_ref,..} => account_ref,
            Self::Sms => "sms",
        }
    }
    fn credential_ref(&self) -> &str {
        match self {
            Self::Max { credential_ref, .. }
            | Self::Gmail { credential_ref, .. }
            | Self::Matrix { credential_ref, .. } | Self::Vk{credential_ref,..} | Self::Yandex{credential_ref,..} => credential_ref,
            Self::Sms => "sms-native:default",
        }
    }
    fn provider(&self) -> &str {
        match self {
            Self::Max { .. } => "max",
            Self::Gmail { .. } => "email",
            Self::Matrix { .. } => "matrix",
            Self::Sms => "sms",
            Self::Vk{..}=>"vk",
            Self::Yandex{..}=>"yandex",
        }
    }
    fn source(&self) -> &str {
        match self {
            Self::Max { .. } => "max",
            Self::Sms => "sms",
            Self::Vk{..}=>"vk",
            Self::Yandex{..}=>"yandex",
            Self::Gmail { account_ref, .. } | Self::Matrix { account_ref, .. } => account_ref,
        }
    }
    fn valid_key(&self, peer: &str, id: &str) -> bool {
        match self {
            Self::Yandex{account_ref,peer_id,own_guid,..}=>account_ref.strip_prefix("yandex:").is_some_and(canonical_positive)
                && peer==*peer_id && yandex_identity(peer) && yandex_identity(own_guid)
                && id.strip_prefix(&format!("{account_ref}|{peer}:")).is_some_and(canonical_positive),
            Self::Vk{account_ref,peer_id,..}=>account_ref.strip_prefix("vk:").is_some_and(canonical_positive)
                && peer==*peer_id && vk_peer(peer)
                && id.strip_prefix(&format!("{account_ref}|{peer}:")).is_some_and(canonical_positive),
            Self::Sms => !peer.is_empty() && peer.len()<=1024 && !peer.chars().any(char::is_control)
                && id.strip_prefix("sms-native:").is_some_and(canonical_positive),
            Self::Max {
                account_ref,
                peer_id,
                ..
            } => {
                let account_valid = account_ref
                    .strip_prefix("max:")
                    .is_some_and(|s| canonical_positive(s));
                let prefix = format!("{account_ref}|{peer_id}:");
                account_valid
                    && canonical_peer(peer_id)
                    && peer == *peer_id
                    && id.strip_prefix(&prefix).is_some_and(canonical_positive)
            }
            Self::Matrix {
                account_ref,
                own_user,
                ..
            } => {
                let valid = account_ref.strip_prefix("matrix:").is_some_and(|v| {
                    v.len() == 28
                        && v.bytes()
                            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                });
                valid
                    && canonical_matrix_user(own_user)
                    && canonical_matrix_room(peer)
                    && id
                        .strip_prefix(&format!("{peer}:"))
                        .is_some_and(|event| matrix_lexeme(event, '$'))
            }
            Self::Gmail { account_ref, .. } => {
                let valid = account_ref.strip_prefix("email:").is_some_and(|v| {
                    v.len() == 28
                        && v.bytes()
                            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
                });
                let prefix = format!("{account_ref}:");
                valid
                    && !peer.is_empty()
                    && id
                        .strip_prefix(&prefix)
                        .and_then(|v| v.split_once(':'))
                        .is_some_and(|(validity, uid)| {
                            canonical_positive(validity) && canonical_positive(uid)
                        })
            }
        }
    }
}
fn vk_peer(raw:&str)->bool{raw.parse::<i64>().is_ok_and(|v|v!=0&&v.to_string()==raw)}
fn canonical_positive(raw: &str) -> bool {
    raw.parse::<u64>()
        .is_ok_and(|v| v > 0 && v.to_string() == raw)
}
fn canonical_peer(raw: &str) -> bool {
    raw.parse::<i64>().is_ok_and(|v| v.to_string() == raw)
}

fn matrix_lexeme(raw: &str, prefix: char) -> bool {
    raw.len() > 1
        && raw.len() <= 1024
        && raw.starts_with(prefix)
        && !raw.chars().any(|c| c.is_control() || c.is_whitespace())
}
fn canonical_matrix_room(raw: &str) -> bool {
    matrix_lexeme(raw, '!')
}
fn canonical_matrix_user(raw: &str) -> bool {
    matrix_lexeme(raw, '@')
        && raw
            .split_once(':')
            .is_some_and(|(local, server)| local.len() > 1 && !server.is_empty())
}

/// Normalized text row from actual selected provider observation. Attachment
/// presence must not be discarded by its producer; unsupported rows refuse.
pub(super) struct InboundMessageRow<'a> {
    pub(super) message_id: &'a str,
    pub(super) peer_id: &'a str,
    pub(super) sender: &'a str,
    pub(super) body: &'a str,
    pub(super) direction: &'a str,
    pub(super) received_at: f64,
    pub(super) sender_is_bot: bool,
    pub(super) edited_at: Option<f64>,
    pub(super) provider_read: Option<bool>,
    pub(super) provider_reply_to: &'a str,
    pub(super) provider_thread_id: &'a str,
    pub(super) reconciliation: bool,
    pub(super) attachments_present: bool,
}
/// Opaque staged message-row evidence, explicitly not a completed poll ACK.
pub(super) struct StagedMessageRows {
    inserted: usize,
    existing: usize,
    metadata_changed: usize,
}
impl StagedMessageRows {
    pub(super) fn counts(&self) -> (usize, usize, usize) {
        (self.inserted, self.existing, self.metadata_changed)
    }
}

pub(super) fn account_current(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
) -> Result<(), InboundWriteError> {
    let mut stmt=db.prepare("SELECT provider,enabled,can_read,credential_ref FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2")?;
    let mut rows = stmt.query(params![owner, account.account_ref()])?;
    let row = rows.next()?.ok_or(InboundWriteError::Scope)?;
    let actual: (String, i64, i64, String) = (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
    if actual.0 != account.provider()
        || actual.1 != 1
        || actual.2 != 1
        || actual.3 != account.credential_ref()
        || rows.next()?.is_some()
    {
        return Err(InboundWriteError::Scope);
    }
    if matches!(account,SelectedIngressAccount::Sms) {
        let enrollment:i64=db.query_row("SELECT COUNT(*) FROM main.legacy_default_account_enrollments WHERE user_id=?1 COLLATE BINARY AND provider='sms' COLLATE BINARY",params![owner],|r|r.get(0))?;
        let native_readable:i64=db.query_row("SELECT COUNT(*) FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND provider='sms' COLLATE BINARY AND enabled=1 AND can_read=1 AND credential_ref='sms-native:default' COLLATE BINARY",params![owner],|r|r.get(0))?;
        let reply:i64=db.query_row("SELECT can_reply FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id='sms' COLLATE BINARY",params![owner],|r|r.get(0))?;
        if enrollment!=1 || native_readable!=1 || reply!=1 {return Err(InboundWriteError::Scope);}
    }
    if let SelectedIngressAccount::Matrix { own_user, .. } = account {
        let display: String = db.query_row("SELECT display_name FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY", params![owner, account.account_ref()], |r|r.get(0))?;
        if display != own_user || !canonical_matrix_user(own_user) {
            return Err(InboundWriteError::Scope);
        }
    }
    Ok(())
}
#[path = "configured_inbound_conversation.rs"]
mod selected_conversation;
use selected_conversation::{conversation, ensure_first_contact};
#[derive(Clone, PartialEq)]
struct MessageState {
    conversation: String,
    sender: String,
    body: String,
    direction: String,
    received_at: f64,
    sender_is_bot: bool,
    edited_at: Option<f64>,
    provider_read: Option<bool>,
    outbox_receipt: String,
    provider_reply_to: Option<String>,
    provider_thread_id: Option<String>,
    deleted_at: Option<f64>,
    seen_at: Option<f64>,
}
impl MessageState {
    fn metadata(&self) -> MessageMetadata<'_> {
        MessageMetadata {
            direction: &self.direction,
            received_at: self.received_at,
            provider_read: self.provider_read,
            sender_is_bot: self.sender_is_bot,
            edited_at: self.edited_at,
            provider_reply_to: self.provider_reply_to.as_deref(),
            provider_thread_id: self.provider_thread_id.as_deref(),
        }
    }
}
fn message(
    db: &Connection,
    owner: &str,
    source: &str,
    id: &str,
) -> Result<Option<MessageState>, InboundWriteError> {
    let mut stmt=db.prepare("SELECT conversation_id,sender,body,direction,received_at,sender_is_bot,edited_at,provider_read,outbox_receipt,provider_reply_to,provider_thread_id,deleted_at,seen_at FROM main.messages WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND message_id=?3 COLLATE BINARY LIMIT 2")?;
    let mut rows = stmt.query(params![owner, source, id])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let sender_is_bot: i64 = row.get(5)?;
    let provider_read: Option<i64> = row.get(7)?;
    if !matches!(sender_is_bot, 0 | 1) || provider_read.is_some_and(|v| !matches!(v, 0 | 1)) {
        return Err(InboundWriteError::Conflict);
    }
    let state = MessageState {
        conversation: row.get(0)?,
        sender: row.get(1)?,
        body: row.get(2)?,
        direction: row.get(3)?,
        received_at: row.get(4)?,
        sender_is_bot: sender_is_bot == 1,
        edited_at: row.get(6)?,
        provider_read: provider_read.map(|v| v == 1),
        outbox_receipt: row.get(8)?,
        provider_reply_to: row.get(9)?,
        provider_thread_id: row.get(10)?,
        deleted_at: row.get(11)?,
        seen_at: row.get(12)?,
    };
    if rows.next()?.is_some() {
        return Err(InboundWriteError::Conflict);
    }
    Ok(Some(state))
}
#[path = "configured_inbound_body.rs"]
mod body;
use body::{apply_body_change, BodyPolicy};
struct RowEffect {
    state: MessageState,
    body_changed: bool,
}
pub(super) fn yandex_identity(value:&str)->bool{
    !value.is_empty()&&value.len()<=200&&value.bytes().all(|b|b.is_ascii_graphic()&&b!=b'|')
}
fn apply_row(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    row: &InboundMessageRow<'_>,
    receipt: &mut StagedMessageRows,
    body_policy: BodyPolicy,
) -> Result<RowEffect, InboundWriteError> {
    use InboundWriteError::{Conflict, Readback, Scope, Unsupported};
    if row.attachments_present && matches!(body_policy, BodyPolicy::RequireUnchanged) {
        return Err(Unsupported);
    }
    if matches!(account, SelectedIngressAccount::Gmail { .. }) && row.sender != row.peer_id {
        return Err(Scope);
    }
    if matches!(account,SelectedIngressAccount::Sms) &&
        (row.sender!=row.peer_id || row.attachments_present || row.sender_is_bot ||
         row.edited_at.is_some() || !row.provider_reply_to.is_empty() || !row.provider_thread_id.is_empty()) {
        return Err(Scope);
    }

    if matches!(account,SelectedIngressAccount::Vk{..}) && !vk_peer(row.sender) {
        return Err(Scope);
    }
    if let SelectedIngressAccount::Yandex{own_guid,..}=account{
        if !yandex_identity(row.sender)||(row.direction=="outgoing")!=(row.sender==own_guid)
            ||row.attachments_present||row.provider_read.is_some()||!row.provider_reply_to.is_empty()||!row.provider_thread_id.is_empty(){
            return Err(Scope);
        }
    }
    if let SelectedIngressAccount::Matrix { own_user, .. } = account {
        if !canonical_matrix_user(row.sender)
            || (row.direction == "outgoing") != (row.sender == own_user)
            || row.attachments_present
        {
            return Err(Scope);
        }
    }
    if row.peer_id.is_empty()
        || row.sender.is_empty()
        || !matches!(row.direction, "incoming" | "outgoing")
        || !row.received_at.is_finite()
        || row.edited_at.is_some_and(|v| !v.is_finite())
        || !account.valid_key(row.peer_id, row.message_id)
    {
        return Err(Scope);
    }
    let source = account.source();
    let cid = conversation(db, owner, account, row.peer_id)?;
    if matches!(account,SelectedIngressAccount::Sms) &&
        message(db,owner,source,row.message_id)?.is_some_and(|prior|prior.direction!=row.direction || (row.direction=="incoming" && !prior.outbox_receipt.is_empty())) {
        return Err(Scope);
    }
    let effect = apply_bound_row(
        db,
        owner,
        source,
        account.account_ref(),
        &cid,
        row,
        receipt,
        body_policy,
    )?;
    if conversation(db, owner, account, row.peer_id)? != cid {
        return Err(Readback);
    }
    Ok(effect)
}

// Exact already-verified row scope shared by active complete pages and the
// separately authorized Telegram passive ordinary path. No workspace,
// listener or cursor operations in this row mutation.
fn apply_bound_row(
    db: &Connection,
    owner: &str,
    source: &str,
    account_ref: &str,
    cid: &str,
    row: &InboundMessageRow<'_>,
    receipt: &mut StagedMessageRows,
    body_policy: BodyPolicy,
) -> Result<RowEffect, InboundWriteError> {
    use InboundWriteError::{Conflict, Readback};
    let before = message(db, owner, source, row.message_id)?;
    let mut body_changed = false;
    let expected = if let Some(old) = before {
        if old.conversation != cid
            || old.sender != row.sender
            || (matches!(body_policy, BodyPolicy::RequireUnchanged | BodyPolicy::VkObservedHistory) && old.body != row.body)
            || old.deleted_at.is_some()
        {
            return Err(Conflict);
        }
        let scope = MessageMergeScope {
            owner,
            source,
            message_id: row.message_id,
            conversation_id: cid,
            account_ref,
        };
        let incoming = IncomingMetadata {
            scope,
            direction: row.direction,
            received_at: row.received_at,
            provider_read: row.provider_read,
            sender_is_bot: row.sender_is_bot,
            edited_at: row.edited_at,
            provider_reply_to: row.provider_reply_to,
            provider_thread_id: row.provider_thread_id,
            reconciliation: row.reconciliation,
        };
        let proposal = propose_ordinary_metadata_merge_for_owner(
            owner,
            incoming,
            Some(PriorMetadata {
                scope,
                values: old.metadata(),
            }),
        )
        .map_err(|_| Conflict)?;
        let mut next = old.clone();
        if let MetadataUpdateCandidate::Proposed(values) = proposal.update {
            if db.execute(
                UPDATE_MESSAGE_METADATA,
                params![
                    values.direction,
                    values.received_at,
                    values.provider_read,
                    values.sender_is_bot,
                    values.edited_at,
                    values.provider_reply_to,
                    values.provider_thread_id,
                    owner,
                    source,
                    row.message_id,
                    cid
                ],
            )? != 1
            {
                return Err(Conflict);
            }
            next.direction = values.direction.to_owned();
            next.received_at = values.received_at;
            next.provider_read = values.provider_read;
            next.sender_is_bot = values.sender_is_bot;
            next.edited_at = values.edited_at;
            next.provider_reply_to = values.provider_reply_to.map(str::to_owned);
            next.provider_thread_id = values.provider_thread_id.map(str::to_owned);
            receipt.metadata_changed += 1;
        }
        body_changed = apply_body_change(db, owner, source, row, &mut next, body_policy)?;
        if body_changed || proposal.summary == SummaryComparison::MetadataChanged {
            db.execute("DELETE FROM conversation_summaries WHERE user_id=?1 AND EXISTS (SELECT 1 FROM messages m WHERE m.user_id=?1 AND m.source=?2 AND m.message_id=?3 AND m.conversation_id=conversation_summaries.conversation_id AND m.rowid<=conversation_summaries.through_message_rowid)",params![owner,source,row.message_id])?;
            let stale:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM conversation_summaries WHERE user_id=?1 AND EXISTS (SELECT 1 FROM messages m WHERE m.user_id=?1 AND m.source=?2 AND m.message_id=?3 AND m.conversation_id=conversation_summaries.conversation_id AND m.rowid<=conversation_summaries.through_message_rowid))",params![owner,source,row.message_id],|r|r.get(0))?;
            if stale {
                return Err(Readback);
            }
        }
        receipt.existing += 1;
        next
    } else {
        let edited_at = row.edited_at.filter(|v| *v != 0.0);
        if db.execute(
            INSERT_MESSAGE,
            params![
                owner,
                source,
                row.message_id,
                cid,
                row.sender,
                row.body,
                row.direction,
                row.received_at,
                row.sender_is_bot,
                edited_at,
                row.provider_read,
                "",
                row.provider_reply_to,
                row.provider_thread_id
            ],
        )? != 1
        {
            return Err(Conflict);
        }
        // Legacy late-item invalidates a summary whose old anchor covers a
        // message at or after this new item's temporal frontier.
        db.execute("DELETE FROM conversation_summaries WHERE user_id=?1 AND conversation_id=?2 AND EXISTS (SELECT 1 FROM messages m WHERE m.user_id=?1 AND m.conversation_id=?2 AND m.rowid<=conversation_summaries.through_message_rowid AND m.received_at>=?3)",params![owner,cid,row.received_at])?;
        let stale:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM conversation_summaries WHERE user_id=?1 AND conversation_id=?2 AND EXISTS (SELECT 1 FROM messages m WHERE m.user_id=?1 AND m.conversation_id=?2 AND m.rowid<=conversation_summaries.through_message_rowid AND m.received_at>=?3))",params![owner,cid,row.received_at],|r|r.get(0))?;
        if stale {
            return Err(Readback);
        }

        receipt.inserted += 1;
        MessageState {
            conversation: cid.to_owned(),
            sender: row.sender.to_owned(),
            body: row.body.to_owned(),
            direction: row.direction.to_owned(),
            received_at: row.received_at,
            sender_is_bot: row.sender_is_bot,
            edited_at,
            provider_read: row.provider_read,
            outbox_receipt: String::new(),
            provider_reply_to: Some(row.provider_reply_to.to_owned()),
            provider_thread_id: Some(row.provider_thread_id.to_owned()),
            deleted_at: None,
            seen_at: None,
        }
    };
    if message(db, owner, source, row.message_id)?.as_ref() != Some(&expected) {
        return Err(Readback);
    }
    Ok(RowEffect {
        state: expected,
        body_changed,
    })
}
fn stage_bound_rows(
    db: &Connection,
    owner: &str,
    account: SelectedIngressAccount<'_>,
    rows: &[InboundMessageRow<'_>],
) -> Result<StagedMessageRows, InboundWriteError> {
    account_current(db, owner, account)?;
    let mut ids = BTreeSet::new();
    let mut expected = Vec::new();
    let mut receipt = StagedMessageRows {
        inserted: 0,
        existing: 0,
        metadata_changed: 0,
    };
    for row in rows {
        if !ids.insert(row.message_id) {
            return Err(InboundWriteError::Conflict);
        }
        expected.push((
            row,
            apply_row(
                db,
                owner,
                account,
                row,
                &mut receipt,
                BodyPolicy::RequireUnchanged,
            )?
            .state,
        ));
    }
    for (row, state) in expected {
        if message(db, owner, account.source(), row.message_id)?.as_ref() != Some(&state)
            || conversation(db, owner, account, row.peer_id)? != state.conversation
        {
            return Err(InboundWriteError::Readback);
        }
    }
    account_current(db, owner, account)?;
    Ok(receipt)
}

/// The provider holds its selected account/canonical row observation and the
/// actual activated writer owner holds the transaction. We recheck the same
/// configured identity and current account/peer/message rows on that tx.
/// This helper is not independently an active writer or effect authorization.
pub(super) fn stage_message_ingress(
    tx: &mut Transaction<'_>,
    store: &ReadStore,
    owner: &VerifiedConfiguredOwner<'_>,
    account: SelectedIngressAccount<'_>,
    rows: &[InboundMessageRow<'_>],
) -> Result<StagedMessageRows, InboundWriteError> {
    stage_message_ingress_checked(tx, store, owner, account, rows, |_| Ok(()))
}

/// Actual private provider receipt rechecks run before the savepoint release.
pub(super) fn stage_message_ingress_checked(
    tx: &mut Transaction<'_>,
    store: &ReadStore,
    owner: &VerifiedConfiguredOwner<'_>,
    account: SelectedIngressAccount<'_>,
    rows: &[InboundMessageRow<'_>],
    after: impl FnOnce(&Connection) -> Result<(), InboundWriteError>,
) -> Result<StagedMessageRows, InboundWriteError> {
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
    let phase = tx.savepoint()?;
    let result = stage_bound_rows(&phase, selected.user_id(), account, rows)?;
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
    after(&phase)?;
    phase.commit()?;
    Ok(result)
}
#[cfg(test)]
#[path = "configured_inbound_write_tests.rs"]
mod tests;

#[path = "configured_inbound_page.rs"]
pub(super) mod page;

#[path = "configured_telegram_passive_ingress.rs"]
pub(crate) mod telegram_passive_ingress;
