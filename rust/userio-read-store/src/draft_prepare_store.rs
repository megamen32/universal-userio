//! Ordinary text-only idempotent draft storage. The existing caller owns
//! the admitted owner, already resolved canonical chat, account/channel,
//! validated request-derived ID and normalized text. This module neither
//! exposes a route nor chooses identity, notification, provider or delivery.
use crate::{
    auth_startup_config::SelectedAuthStartup,
    configured_owner_principal::VerifiedConfiguredOwner,
    conversation_identity::{lookup_conversation_identity, ConversationIdentity},
    primary_write_transaction::{
        execute_configured_write, execute_stored_write, PrimaryWriteError, PrimaryWriteOperation,
    },
    private_stored_token::VerifiedStoredToken,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

#[derive(Debug)]
pub(crate) enum PrepareTextError {
    BindingChanged,
    InvalidRequest,
    Unsupported,
    AccountUnavailable,
    Admission(PrimaryWriteError),
    MediaConflict,
    RequestConflict,
    InFlight,
    Changed,
    InvalidMedia(serde_json::Error),
    Storage(rusqlite::Error),
}

impl From<PrimaryWriteError> for PrepareTextError {
    fn from(error: PrimaryWriteError) -> Self {
        Self::Admission(error)
    }
}
impl From<rusqlite::Error> for PrepareTextError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PreparedTextDraft {
    pub(crate) status: String,
    pub(crate) receipt: String,
    pub(crate) created: bool,
}

pub(crate) struct StoredDraft {
    pub(crate) owner: String,
    pub(crate) id: String,
    pub(crate) conversation: String,
    pub(crate) body: String,
    pub(crate) status: String,
    pub(crate) receipt: Option<String>,
    pub(crate) media: String,
}

pub(crate) fn read_existing(
    connection: &Connection,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
) -> Result<Option<StoredDraft>, PrepareTextError> {
    Ok(connection
        .query_row(
            include_str!("draft_prepare_store_select.sql"),
            params![owner.user_id(), draft_id],
            |r| {
                Ok(StoredDraft {
                    owner: r.get(0)?,
                    id: r.get(1)?,
                    conversation: r.get(2)?,
                    body: r.get(3)?,
                    status: r.get(4)?,
                    receipt: r.get(5)?,
                    media: r.get(6)?,
                })
            },
        )
        .optional()?)
}

/// Store side only for the ordinary, unanchored, no-upload text path.
/// A retry neither updates the row nor overwrites an existing receipt.
/// Rechecking the same admitted conversation binding and immediate
/// transaction preserves serialized read/create/compare for this path.
pub(crate) fn prepare_text_draft(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
    conversation_id: &str,
    account_ref: &str,
    channel: &str,
    text: &str,
    now: f64,
) -> Result<PreparedTextDraft, PrepareTextError> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = prepare_text_draft_in_transaction(
        &tx,
        owner,
        draft_id,
        conversation_id,
        account_ref,
        channel,
        text,
        now,
    )?;
    tx.commit()?;
    Ok(result)
}

fn prepare_text_draft_in_transaction(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
    conversation_id: &str,
    account_ref: &str,
    channel: &str,
    text: &str,
    now: f64,
) -> Result<PreparedTextDraft, PrepareTextError> {
    let binding: Option<(String, String)> = tx
        .query_row(
            include_str!("draft_prepare_store_binding.sql"),
            params![owner.user_id(), conversation_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if binding.as_ref().map(|(a, s)| (a.as_str(), s.as_str())) != Some((account_ref, channel)) {
        return Err(PrepareTextError::BindingChanged);
    }
    let previous = read_existing(&tx, owner, draft_id)?;
    let created = previous.is_none();
    let row = if let Some(previous) = previous {
        previous
    } else {
        if tx.execute(
            include_str!("draft_add_text_insert.sql"),
            params![owner.user_id(), draft_id, conversation_id, text, now],
        )? != 1
        {
            return Err(PrepareTextError::Changed);
        }
        read_existing(&tx, owner, draft_id)?.ok_or(PrepareTextError::Changed)?
    };
    if row.owner != owner.user_id() || row.id != draft_id {
        return Err(PrepareTextError::Changed);
    }
    // Same first conflict as legacy prepare_manual_message: media then body/chat.
    if serde_json::from_str::<Value>(&row.media).map_err(PrepareTextError::InvalidMedia)?
        != serde_json::json!([])
    {
        return Err(PrepareTextError::MediaConflict);
    }
    if row.conversation != conversation_id || row.body != text {
        return Err(PrepareTextError::RequestConflict);
    }
    if row.status == "sending" {
        return Err(PrepareTextError::InFlight);
    }
    let receipt = row.receipt.unwrap_or_default();
    if created && (row.status != "proposed" || !receipt.is_empty()) {
        return Err(PrepareTextError::Changed);
    }
    let prepared = PreparedTextDraft {
        status: row.status,
        receipt,
        created,
    };
    Ok(prepared)
}

/// The existing known-conversation plain-text MCP compose subset. No new
/// recipient resolution, media, formatting write, reply anchor or provider.
pub(crate) struct KnownTextPrepare<'a> {
    conversation_id: &'a str,
    account_ref: Option<&'a str>,
    text: &'a str,
    request_id: &'a str,
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c)
}

pub(crate) fn parse_known_text_prepare(
    args: &Value,
) -> Result<KnownTextPrepare<'_>, PrepareTextError> {
    let fields = args.as_object().ok_or(PrepareTextError::InvalidRequest)?;
    if fields
        .keys()
        .any(|k| matches!(k.as_str(), "identifier" | "media" | "reply_to" | "entities"))
    {
        return Err(PrepareTextError::Unsupported);
    }
    if fields.keys().any(|k| {
        !matches!(
            k.as_str(),
            "conversation_id" | "account_ref" | "text" | "request_id"
        )
    }) {
        return Err(PrepareTextError::InvalidRequest);
    }
    let conversation_id = fields
        .get("conversation_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(PrepareTextError::InvalidRequest)?;
    let raw_text = fields
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| s.chars().count() <= 65536)
        .ok_or(PrepareTextError::InvalidRequest)?;
    let text = raw_text.trim_matches(python_space);
    if text.is_empty() {
        return Err(PrepareTextError::InvalidRequest);
    }
    let request_id = fields
        .get("request_id")
        .and_then(Value::as_str)
        .filter(|s| {
            (16..=80).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
        .ok_or(PrepareTextError::InvalidRequest)?;
    let account_ref = fields
        .get("account_ref")
        .map(|v| {
            v.as_str()
                .filter(|s| s.chars().count() <= 128)
                .ok_or(PrepareTextError::InvalidRequest)
        })
        .transpose()?;
    Ok(KnownTextPrepare {
        conversation_id,
        account_ref,
        text,
        request_id,
    })
}

pub(crate) enum TextPrepareRequest<'a> {
    Known(KnownTextPrepare<'a>),
    Literal(LiteralTextPrepare<'a>),
}

pub(crate) struct LiteralTextPrepare<'a> {
    account_ref: &'a str,
    identifier: &'a str,
    text: &'a str,
    request_id: &'a str,
}

#[path = "draft_prepare_store_literal.rs"]
mod literal;
use literal::apply_admitted_text_prepare;
pub(crate) use literal::parse_text_prepare;

// Exact legacy ContactStart.account selects enabled owner account with
// stored can_reply, not a live provider/connector capability. Reobserve
// on this transaction before and after the write; stable alias only.
fn observe_known_chat(
    tx: &Connection,
    owner: &AdmittedOwner<'_>,
    request: &KnownTextPrepare<'_>,
) -> Result<ConversationIdentity, PrepareTextError> {
    let chat = lookup_conversation_identity(tx, owner, request.conversation_id)?
        .ok_or(PrepareTextError::BindingChanged)?;
    let canonical = lookup_conversation_identity(tx, owner, &chat.id)?
        .ok_or(PrepareTextError::BindingChanged)?;
    if chat != canonical
        || chat.account_ref.is_empty()
        || chat.account_ref.trim_matches(python_space) != chat.account_ref
        || request
            .account_ref
            .is_some_and(|a| !a.is_empty() && a != chat.account_ref)
    {
        return Err(PrepareTextError::BindingChanged);
    }
    // The existing VK compose path invokes its upload factory even for
    // ordinary text; that is not this provider-free operation.
    if chat.source.is_empty() || chat.source == "vk" {
        return Err(PrepareTextError::Unsupported);
    }
    let mut statement=tx.prepare("SELECT enabled,can_reply FROM main.provider_accounts WHERE user_id=?1 AND id=?2 COLLATE BINARY LIMIT 2")?;
    let mut rows = statement.query(params![owner.user_id(), chat.account_ref])?;
    let Some(row) = rows.next()? else {
        return Err(PrepareTextError::AccountUnavailable);
    };
    let flags = (row.get::<_, i64>(0)?, row.get::<_, i64>(1)?);
    if rows.next()?.is_some() || flags.0 == 0 || flags.1 == 0 {
        return Err(PrepareTextError::AccountUnavailable);
    }
    Ok(chat)
}

fn has_table(tx: &Connection, name: &str) -> Result<bool, PrepareTextError> {
    Ok(tx
        .query_row(
            "SELECT 1 FROM main.sqlite_schema WHERE type='table' AND name=?1 COLLATE BINARY",
            [name],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

pub(crate) fn ensure_plain_readback(
    tx: &Connection,
    owner: &AdmittedOwner<'_>,
    draft_id: &str,
) -> Result<(), PrepareTextError> {
    for (table, sql) in [
        (
            "vk_web_files",
            "SELECT 1 FROM main.vk_web_files WHERE user_id=?1 AND draft_id=?2 LIMIT 1",
        ),
        (
            "max_web_files",
            "SELECT 1 FROM main.max_web_files WHERE user_id=?1 AND draft_id=?2 LIMIT 1",
        ),
        (
            "draft_reply_origins",
            "SELECT 1 FROM main.draft_reply_origins WHERE user_id=?1 AND draft_id=?2 LIMIT 1",
        ),
    ] {
        if has_table(tx, table)?
            && tx
                .query_row(sql, params![owner.user_id(), draft_id], |_| Ok(()))
                .optional()?
                .is_some()
        {
            return Err(PrepareTextError::Unsupported);
        }
    }
    if has_table(tx, "draft_formatting")? {
        let entities: Option<String> = tx
            .query_row(
                "SELECT entities FROM main.draft_formatting WHERE user_id=?1 AND draft_id=?2",
                params![owner.user_id(), draft_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = entities {
            if serde_json::from_str::<Value>(&raw).map_err(PrepareTextError::InvalidMedia)?
                != json!([])
            {
                return Err(PrepareTextError::Unsupported);
            }
        }
    }
    Ok(())
}

pub(crate) fn manual_draft_id(owner_id: &str, request_id: &str) -> String {
    let hash = Sha256::digest(format!("{owner_id}:{request_id}").as_bytes());
    format!("draft_web_{hash:x}")
}

pub(crate) fn apply_admitted_prepare(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &KnownTextPrepare<'_>,
    now: f64,
) -> Result<Value, PrepareTextError> {
    if !now.is_finite() {
        return Err(PrepareTextError::InvalidRequest);
    }
    let chat = observe_known_chat(tx, owner, request)?;
    let draft_id = manual_draft_id(owner.user_id(), request.request_id);
    ensure_plain_readback(tx, owner, &draft_id)?;
    let prepared = prepare_text_draft_in_transaction(
        tx,
        owner,
        &draft_id,
        &chat.id,
        &chat.account_ref,
        &chat.source,
        request.text,
        now,
    )?;
    if observe_known_chat(tx, owner, request)? != chat {
        return Err(PrepareTextError::BindingChanged);
    }
    let created_at: f64 = tx.query_row(
        "SELECT created_at FROM main.drafts WHERE user_id=?1 AND id=?2",
        params![owner.user_id(), draft_id],
        |r| r.get(0),
    )?;
    if !created_at.is_finite() || (prepared.created && created_at != now) {
        return Err(PrepareTextError::Changed);
    }
    ensure_plain_readback(tx, owner, &draft_id)?;
    let delivery = userio_core::command::execute_pure(
        &json!({"version":1,"request_id":"prepare","operation":"delivery.present_receipt","input":{"receipt":prepared.receipt}}),
    );
    if delivery["ok"] != true {
        return Err(PrepareTextError::Changed);
    }
    let mut response = json!({"ok":true,"conversation_id":chat.id,"channel":chat.source,"peer":null,"draft_id":draft_id,"body":request.text,"status":prepared.status,"expected_attachments":[],"reply_to":null,"entities":[],"approval_required":prepared.status=="proposed"});
    response
        .as_object_mut()
        .ok_or(PrepareTextError::Changed)?
        .extend(
            delivery["result"]
                .as_object()
                .ok_or(PrepareTextError::Changed)?
                .clone(),
        );
    Ok(response)
}

/// Reuse the exact same response and binding on a retained read-only
/// snapshot after commit. The row must exist before invoking the idempotent
/// prepare helper; no insert can be attempted from this readback.
pub(crate) fn verify_committed_plain_prepare(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &KnownTextPrepare<'_>,
    now: f64,
) -> Result<Value, PrepareTextError> {
    if !tx.is_readonly("main")?
        || !tx.query_row("PRAGMA query_only", [], |row| row.get::<_, bool>(0))?
    {
        return Err(PrepareTextError::Changed);
    }
    let id = manual_draft_id(owner.user_id(), request.request_id);
    if read_existing(tx, owner, &id)?.is_none() {
        return Err(PrepareTextError::Changed);
    }
    apply_admitted_prepare(tx, owner, request, now)
}

pub(crate) fn direct_prepare_error(
    db: &Connection,
    owner: &AdmittedOwner<'_>,
    request: &KnownTextPrepare<'_>,
    error: &PrepareTextError,
) -> &'static str {
    match error {
        PrepareTextError::BindingChanged => {
            match lookup_conversation_identity(db, owner, request.conversation_id) {
                Ok(None) => "conversation_not_found",
                Ok(Some(chat))
                    if request
                        .account_ref
                        .is_some_and(|a| !a.is_empty() && a != chat.account_ref) =>
                {
                    "contact_account_conflict"
                }
                _ => "conversation_binding_changed",
            }
        }
        PrepareTextError::AccountUnavailable => {
            let chat = lookup_conversation_identity(db, owner, request.conversation_id)
                .ok()
                .flatten();
            if let Some(chat) = chat {
                if chat.account_ref.is_empty() {
                    return "contact_account_required";
                }
                match db.query_row("SELECT enabled,can_reply FROM main.provider_accounts WHERE user_id=?1 AND id=?2 COLLATE BINARY",params![owner.user_id(),chat.account_ref],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional(){
                    Ok(None)=>"contact_account_not_found",
                    Ok(Some((0,_)))=>"contact_account_disabled",
                    Ok(Some((_,0)))=>"contact_account_not_reply_capable",
                    _=>"contact_account_unavailable",
                }
            } else {
                "contact_account_not_found"
            }
        }
        PrepareTextError::RequestConflict => "Этот запрос уже относится к другому сообщению",
        PrepareTextError::MediaConflict => "draft_media_conflict",
        PrepareTextError::InFlight => {
            "Результат отправки уточняется. Не отправляйте это сообщение повторно."
        }
        PrepareTextError::Unsupported => "prepare_unsupported",
        _ => "draft_prepare_unavailable",
    }
}

/// Actual retained stored bearer and writable transaction, using the
/// already-owned writer connection only. No provider/notification/send.
pub(crate) fn apply_primary_stored_prepare_request(
    connection: &mut Connection,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let request = parse_text_prepare(args)?;
    execute_stored_write(
        connection,
        bearer,
        read_outer,
        read_inner,
        PrimaryWriteOperation::MessagesPrepare,
        clock,
        |tx, owner, now| apply_admitted_text_prepare(tx, owner, &request, now),
    )
}

pub(crate) fn apply_primary_configured_prepare_request(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, PrepareTextError> {
    let request = parse_text_prepare(args)?;
    execute_configured_write(
        connection,
        policy,
        authorization,
        read_store,
        read_outer,
        read_inner,
        PrimaryWriteOperation::MessagesPrepare,
        clock,
        |tx, owner, now| apply_admitted_text_prepare(tx, owner, &request, now),
    )
}

#[cfg(test)]
#[path = "draft_prepare_store_tests.rs"]
mod tests;
