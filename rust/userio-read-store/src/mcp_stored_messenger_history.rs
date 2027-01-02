//! Actual literal SMS/WA/Matrix/DION/VK/MAX/Yandex stored messenger history. Exact static empty
//! connector registry and non-linked owner are mandatory; no refresh,
//! provider acknowledgement, selected connector fallback or media bytes.
use crate::{
    auth_startup_config::SelectedAuthStartup,
    conversation_identity::lookup_conversation_identity,
    primary_write_transaction::{execute_stored_write, PrimaryWriteError, PrimaryWriteOperation},
    private_stored_token::VerifiedStoredToken,
    AdmittedOwner,
};
use base64::{engine::general_purpose::URL_SAFE, Engine};
use rusqlite::{
    params, params_from_iter, types::Value as SqlValue, Connection, OptionalExtension, Transaction,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use userio_core::source_projection::{canonical_author, canonical_source, Author, Routing, Source};

#[derive(Debug)]
pub(crate) enum StoredMessengerHistoryError {
    Admission(PrimaryWriteError),
    Refused(&'static str),
    Unavailable,
    Storage(rusqlite::Error),
}
impl From<PrimaryWriteError> for StoredMessengerHistoryError {
    fn from(error: PrimaryWriteError) -> Self {
        Self::Admission(error)
    }
}
impl From<rusqlite::Error> for StoredMessengerHistoryError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

pub(crate) struct StoredHistoryRequest<'a> {
    account_ref: &'a str,
    conversation_id: &'a str,
    limit: usize,
    cursor: &'a str,
}
pub(crate) fn parse_stored_messenger_history(
    args: &Value,
) -> Result<StoredHistoryRequest<'_>, StoredMessengerHistoryError> {
    use StoredMessengerHistoryError::*;
    let fields = args.as_object().ok_or(Refused("invalid_arguments"))?;
    let account_ref = fields
        .get("account_ref")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(Refused("account_not_found"))?;
    let conversation_id = fields
        .get("conversation_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(Refused("conversation_not_found"))?;
    let limit = match fields.get("limit") {
        None => 50,
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=100).contains(n))
            .ok_or(Refused("limit_must_be_1_to_100"))? as usize,
    };
    let cursor = match fields.get("cursor") {
        None => "",
        Some(v) => v
            .as_str()
            .filter(|s| s.chars().count() <= 1024)
            .ok_or(Refused("invalid_cursor"))?,
    };
    match fields.get("refresh") {
        None | Some(Value::Bool(false)) => (),
        Some(Value::Bool(true)) => return Err(Unavailable),
        _ => return Err(Refused("refresh_must_be_boolean")),
    };
    Ok(StoredHistoryRequest {
        account_ref,
        conversation_id,
        limit,
        cursor,
    })
}

#[derive(PartialEq, Eq)]
struct Chat {
    id: String,
    provider: String,
    peer: String,
    kind: String,
}
fn observe_chat_shape(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    request: &StoredHistoryRequest<'_>,
) -> Result<Chat, StoredMessengerHistoryError> {
    use StoredMessengerHistoryError::*;
    if owner.user_id().starts_with("link_") {
        return Err(Unavailable);
    }
    let account:Option<(String,i64,i64)>=db.query_row(
        "SELECT provider,enabled,can_read FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",
        params![owner.user_id(),request.account_ref],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    ).optional()?;
    let Some((provider, enabled, read)) = account else {
        return Err(Refused("account_not_found"));
    };
    if enabled == 0 || read == 0 {
        return Err(Refused("history_not_allowed"));
    }
    // The empty-registry legacy path treats literal Matrix exactly like
    // SMS/WA here: no provider-specific alias mapping or live refresh.
    // The exact enrolled account, stored literal source and peer checks
    // below remain mandatory.
    if !matches!(provider.as_str(), "sms" | "whatsapp" | "matrix" | "dion" | "vk" | "max" | "yandex") {
        return Err(Unavailable);
    }
    let chat = lookup_conversation_identity(db, owner, request.conversation_id)?
        .ok_or(Refused("conversation_not_found"))?;
    if chat.account_ref != request.account_ref {
        return Err(Refused("conversation_not_found"));
    }
    if chat.source != provider {
        return Err(Refused("account_source_conflict"));
    }
    let kind:String=db.query_row("SELECT conversation_kind FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",
        params![owner.user_id(),chat.id],|r|r.get(0))?;
    Ok(Chat {
        id: chat.id,
        provider,
        peer: chat.peer_id,
        kind,
    })
}

fn observe_chat(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    request: &StoredHistoryRequest<'_>,
) -> Result<Chat, StoredMessengerHistoryError> {
    let chat = observe_chat_shape(db, owner, request)?;
    if chat.peer.is_empty() || chat.kind.is_empty() {
        return Err(StoredMessengerHistoryError::Unavailable);
    }
    Ok(chat)
}

fn decode_cursor(
    raw: &str,
    account: &str,
    conversation: &str,
) -> Result<Option<(f64, i64)>, StoredMessengerHistoryError> {
    use StoredMessengerHistoryError::Refused;
    if raw.is_empty() {
        return Ok(None);
    }
    let bytes = URL_SAFE
        .decode(raw)
        .map_err(|_| Refused("invalid_cursor"))?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| Refused("invalid_cursor"))?;
    if value["account_ref"].as_str() != Some(account)
        || value["conversation_id"].as_str() != Some(conversation)
    {
        return Err(Refused("invalid_cursor"));
    }
    let at = value["at"]
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or(Refused("invalid_cursor"))?;
    let rowid = value["rowid"].as_i64().ok_or(Refused("invalid_cursor"))?;
    Ok(Some((at, rowid)))
}
fn encode_cursor(
    account: &str,
    conversation: &str,
    at: f64,
    rowid: i64,
) -> Result<String, StoredMessengerHistoryError> {
    use StoredMessengerHistoryError::Unavailable;
    if !at.is_finite() {
        return Err(Unavailable);
    }
    let fields = BTreeMap::from([
        ("account_ref", json!(account)),
        ("at", json!(at)),
        ("conversation_id", json!(conversation)),
        ("rowid", json!(rowid)),
    ]);
    let cursor = URL_SAFE.encode(serde_json::to_vec(&fields).map_err(|_| Unavailable)?);
    if cursor.len() > 1024 {
        return Err(Unavailable);
    }
    Ok(cursor)
}
struct Message {
    rowid: i64,
    source: String,
    id: String,
    sender: String,
    body: String,
    direction: String,
    at: f64,
    edited: Option<f64>,
    reply: String,
    thread: String,
}
fn media_for(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    message: &Message,
) -> Result<Vec<Value>, StoredMessengerHistoryError> {
    use StoredMessengerHistoryError::Unavailable;
    let mut stmt=db.prepare("SELECT kind,filename,content_type,size,idx,attachment_id FROM main.message_attachments
        WHERE user_id=?1 COLLATE BINARY AND source=?2 COLLATE BINARY AND message_id=?3 COLLATE BINARY ORDER BY idx LIMIT 101")?;
    let rows = stmt.query_map(params![owner.user_id(), message.source, message.id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, Option<String>>(5)?,
        ))
    })?;
    let mut media = Vec::new();
    for (index, row) in rows.enumerate() {
        let (kind, filename, mime, size, idx, attachment) = row?;
        // Never reinterpret another provider's routing metadata in the
        // literal SMS/WA/Matrix/DION/VK/MAX/Yandex path or disclose its provider_ref.
        if index >= 100 || kind == "telegram_routing" {
            return Err(Unavailable);
        }
        media.push(json!({"kind":kind,"filename":filename,"content_type":mime,"size":size,"idx":idx,
            "message_id":message.id,"attachment_index":index,"attachment_id":attachment.unwrap_or_default()}));
    }
    Ok(media)
}
fn project_message(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    account: &str,
    chat: &Chat,
    message: &Message,
) -> Result<Value, StoredMessengerHistoryError> {
    use StoredMessengerHistoryError::Unavailable;
    if message.source != chat.provider
        || message.id.is_empty()
        || !message.at.is_finite()
        || message.edited.is_some_and(|v| !v.is_finite())
    {
        return Err(Unavailable);
    }
    // DION stored IDs are canonical account/peer-scoped keys. The legacy
    // stored projection refuses any mismatch instead of exposing a guessed
    // provider ID. Other literal providers retain their raw message IDs.
    let provider_message_id = if chat.provider == "dion" {
        let prefix = format!("{account}|{}:", chat.peer);
        message.id.strip_prefix(prefix.as_str())
            .filter(|id| {
                (1..=160).contains(&id.len())
                    && id.bytes().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-'))
            })
            .ok_or(Unavailable)?
    } else if matches!(chat.provider.as_str(), "vk" | "max") {
        // Both providers require an exact positive ASCII decimal string.
        // MAX also preserves the legacy peer-owned key; the conversation's
        // owner/account/source and exact peer were checked in this snapshot.
        let prefix = format!("{account}|{}:", chat.peer);
        message
            .id
            .strip_prefix(prefix.as_str())
            .or_else(|| {
                if chat.provider == "max" {
                    message.id.strip_prefix(format!("max-{}-", chat.peer).as_str())
                } else {
                    None
                }
            })
            .filter(|id| {
                id.as_bytes().first().is_some_and(|b| matches!(*b, b'1'..=b'9'))
                    && id.bytes().all(|b| b.is_ascii_digit())
            })
            .ok_or(Unavailable)?
    } else {
        message.id.as_str()
    };
    let routing = Routing::default();
    let author = canonical_author(
        Author {
            channel: &chat.provider,
            account_ref: account,
            conversation_kind: &chat.kind,
            peer_id: &chat.peer,
            direction: &message.direction,
            sender: &message.sender,
            sender_name: "",
            gmail_sender_id: "",
        },
        routing,
    );
    let source = canonical_source(
        Source {
            account_ref: account,
            conversation_id: &chat.id,
            peer_id: &chat.peer,
            conversation_kind: &chat.kind,
            channel: &chat.provider,
            message_id: &message.id,
            provider_message_id,
            direction: &message.direction,
            thread_id: &message.thread,
            reply_to: &message.reply,
        },
        routing,
    );
    Ok(
        json!({"source":source,"author":author,"text":message.body,"at":message.at,"edited_at":message.edited,
        "media":media_for(db,owner,message)?}),
    )
}

fn page_in_transaction(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &StoredHistoryRequest<'_>,
) -> Result<Value, StoredMessengerHistoryError> {
    use StoredMessengerHistoryError::Unavailable;
    let chat = observe_chat(tx, owner, request)?;
    let cursor = decode_cursor(request.cursor, request.account_ref, &chat.id)?;
    let mut params = vec![
        SqlValue::Text(owner.user_id().into()),
        SqlValue::Text(chat.id.clone()),
    ];
    let predicate = if let Some((at, rowid)) = cursor {
        params.extend([
            SqlValue::Real(at),
            SqlValue::Real(at),
            SqlValue::Integer(rowid),
        ]);
        " AND (received_at<? OR (received_at=? AND rowid<?))"
    } else {
        ""
    };
    params.push(SqlValue::Integer((request.limit + 1) as i64));
    let sql = format!(
        "SELECT rowid,source,message_id,sender,body,direction,received_at,edited_at,
        COALESCE(provider_reply_to,''),COALESCE(provider_thread_id,'')
        FROM main.messages WHERE user_id=? COLLATE BINARY AND conversation_id=? COLLATE BINARY
        AND deleted_at IS NULL{predicate} ORDER BY received_at DESC,rowid DESC LIMIT ?"
    );
    let mut stmt = tx.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| {
        Ok(Message {
            rowid: r.get(0)?,
            source: r.get(1)?,
            id: r.get(2)?,
            sender: r.get(3)?,
            body: r.get(4)?,
            direction: r.get(5)?,
            at: r.get(6)?,
            edited: r.get(7)?,
            reply: r.get(8)?,
            thread: r.get(9)?,
        })
    })?;
    let mut rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let more = rows.len() > request.limit;
    rows.truncate(request.limit);
    let next = if more {
        let last = rows.last().ok_or(Unavailable)?;
        encode_cursor(request.account_ref, &chat.id, last.at, last.rowid)?
    } else {
        String::new()
    };
    let messages = rows
        .iter()
        .rev()
        .map(|message| project_message(tx, owner, request.account_ref, &chat, message))
        .collect::<Result<Vec<_>, _>>()?;
    if observe_chat(tx, owner, request)? != chat {
        return Err(Unavailable);
    }
    let result = json!({"ok":true,"schema":"userio.messenger.v1","account_ref":request.account_ref,"conversation_id":chat.id,
        "messages":messages,"next_cursor":next,"partial":true,"fresh":false,"mode":"stored","more_stored":more});
    if !userio_core::read_contract::stored_history(
        request.account_ref,
        &json!({"conversation_id":chat.id,"limit":request.limit}),
        &result,
    ) {
        return Err(Unavailable);
    }
    Ok(result)
}

pub(crate) fn apply_primary_stored_messenger_history(
    writer: &mut Connection,
    policy: &SelectedAuthStartup,
    bearer: &str,
    outer: &VerifiedStoredToken<'_>,
    inner: &VerifiedStoredToken<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, StoredMessengerHistoryError> {
    use StoredMessengerHistoryError::Unavailable;
    if !policy.proves_empty_messenger_registry() || outer.metadata().owner_id().starts_with("link_")
    {
        return Err(Unavailable);
    }
    let request = parse_stored_messenger_history(args)?;
    execute_stored_write(
        writer,
        bearer,
        outer,
        inner,
        PrimaryWriteOperation::MessengerStoredHistory,
        clock,
        |tx, owner, _| page_in_transaction(tx, owner, &request),
    )
}

#[path = "sms_account_event_page.rs"]
mod sms_account_event_page;

/// Private stored SMS account feed for an existing admitted full-owner
/// consumer. Public activation and proof of the legacy provider binding are
/// intentionally outside this source-only lane.
pub(crate) fn project_admitted_sms_account_events(
    tx: &Transaction<'_>,
    policy: &SelectedAuthStartup,
    owner: &AdmittedOwner<'_>,
    account: &str,
    after: Option<i64>,
    limit: usize,
) -> Result<Value, StoredMessengerHistoryError> {
    use crate::primary_write_transaction::operation_capability_enabled;
    use sms_account_event_page::{sms_account_events, SmsAccountEventError as EventError};
    use StoredMessengerHistoryError::*;
    if !policy.proves_empty_messenger_registry()
        || owner.user_id().starts_with("link_")
        || tx.is_autocommit()
    {
        return Err(Unavailable);
    }
    if !operation_capability_enabled(
        tx,
        owner.user_id(),
        PrimaryWriteOperation::MessengerStoredHistory,
    )? {
        return Err(Refused("account_or_user_read_disabled"));
    }
    let value = sms_account_events(tx, owner, account, after, limit, |row| {
        let convert = |error| match error {
            Refused(reason) => EventError::Refused(reason),
            Storage(error) => EventError::Storage(error),
            _ => EventError::Unavailable,
        };
        let request = StoredHistoryRequest {
            account_ref: account,
            conversation_id: &row.conversation_id,
            limit,
            cursor: "",
        };
        let chat = observe_chat(tx, owner, &request).map_err(convert)?;
        if chat.id != row.conversation_id || chat.provider != "sms" {
            return Err(EventError::Unavailable);
        }
        let message = Message {
            rowid: row.rowid,
            source: row.source.clone(),
            id: row.message_id.clone(),
            sender: row.sender.clone(),
            body: row.body.clone(),
            direction: row.direction.clone(),
            at: row.received_at,
            edited: row.edited_at,
            reply: row.reply.clone(),
            thread: row.thread.clone(),
        };
        project_message(tx, owner, account, &chat, &message).map_err(convert)
    })
    .map_err(|error| match error {
        EventError::Refused(reason) => Refused(reason),
        EventError::Storage(error) => Storage(error),
        EventError::Unavailable => Unavailable,
    })?;
    if !operation_capability_enabled(
        tx,
        owner.user_id(),
        PrimaryWriteOperation::MessengerStoredHistory,
    )? {
        return Err(Refused("account_or_user_read_disabled"));
    }
    Ok(value)
}

#[path = "retained_contact_check.rs"]
mod retained_contact_check;

/// Private retained-only contact metadata over the exact existing admitted
/// SMS/WhatsApp stored page reader. No username lookup, refresh, draft expiry,
/// provider activation or new public route. The caller retains full-owner
/// authentication and supplies the trusted check time.
pub(crate) fn project_admitted_retained_contact_check(
    tx: &Transaction<'_>,
    policy: &SelectedAuthStartup,
    owner: &AdmittedOwner<'_>,
    account: &str,
    conversation: &str,
    limit: usize,
    max_pages: usize,
    checked_at: f64,
) -> Result<Value, StoredMessengerHistoryError> {
    use crate::primary_write_transaction::operation_capability_enabled;
    use retained_contact_check::{retained_contact_check, ContactCheckScope, ContactPageError};
    use StoredMessengerHistoryError::*;
    if !policy.proves_empty_messenger_registry()
        || owner.user_id().starts_with("link_")
        || tx.is_autocommit()
    {
        return Err(Unavailable);
    }
    if !operation_capability_enabled(
        tx,
        owner.user_id(),
        PrimaryWriteOperation::MessengerStoredHistory,
    )? {
        return Err(Refused("account_or_user_read_disabled"));
    }
    let original = StoredHistoryRequest {
        account_ref: account,
        conversation_id: conversation,
        limit,
        cursor: "",
    };
    let chat = observe_chat_shape(tx, owner, &original)?;
    let scope = ContactCheckScope {
        owner: owner.user_id(),
        account,
        channel: &chat.provider,
        conversation: &chat.id,
        peer: &chat.peer,
        kind: &chat.kind,
    };
    let value = retained_contact_check(scope, limit, max_pages, checked_at, |cursor, limit| {
        let request = StoredHistoryRequest {
            account_ref: account,
            conversation_id: &chat.id,
            limit,
            cursor,
        };
        page_in_transaction(tx, owner, &request).map_err(|error| match error {
            Refused(reason @ ("history_not_allowed" | "account_or_user_read_disabled")) => {
                ContactPageError::Denied(reason)
            }
            _ => ContactPageError::Unavailable,
        })
    })
    .map_err(|error| match error {
        ContactPageError::Invalid(reason) | ContactPageError::Denied(reason) => Refused(reason),
        ContactPageError::Unavailable => Unavailable,
    })?;
    if observe_chat_shape(tx, owner, &original)? != chat
        || !operation_capability_enabled(
            tx,
            owner.user_id(),
            PrimaryWriteOperation::MessengerStoredHistory,
        )?
    {
        return Err(Unavailable);
    }
    Ok(value)
}
