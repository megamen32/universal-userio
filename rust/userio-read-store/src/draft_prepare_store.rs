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

pub(crate) fn parse_text_prepare(args: &Value) -> Result<TextPrepareRequest<'_>, PrepareTextError> {
    let fields = args.as_object().ok_or(PrepareTextError::InvalidRequest)?;
    if !fields.contains_key("identifier") {
        return parse_known_text_prepare(args).map(TextPrepareRequest::Known);
    }
    if fields
        .keys()
        .any(|k| matches!(k.as_str(), "media" | "reply_to" | "entities"))
    {
        return Err(PrepareTextError::Unsupported);
    }
    if fields.keys().any(|k| {
        !matches!(
            k.as_str(),
            "conversation_id" | "account_ref" | "identifier" | "text" | "request_id"
        )
    }) || fields
        .get("conversation_id")
        .is_some_and(|v| v.as_str().is_none_or(|s| !s.is_empty()))
    {
        return Err(PrepareTextError::InvalidRequest);
    }
    let text = fields
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| s.chars().count() <= 65_536)
        .map(|s| s.trim_matches(python_space))
        .filter(|s| !s.is_empty())
        .ok_or(PrepareTextError::InvalidRequest)?;
    let account_ref = fields
        .get("account_ref")
        .and_then(Value::as_str)
        .filter(|s| s.chars().count() <= 128)
        .map(|s| s.trim_matches(python_space))
        .filter(|s| !s.is_empty())
        .ok_or(PrepareTextError::InvalidRequest)?;
    let identifier = fields
        .get("identifier")
        .and_then(Value::as_str)
        .filter(|s| s.chars().count() <= 256)
        .map(|s| s.trim_matches(python_space))
        .filter(|s| !s.is_empty())
        .ok_or(PrepareTextError::InvalidRequest)?;
    let request_id = fields
        .get("request_id")
        .and_then(Value::as_str)
        .filter(|s| {
            (16..=80).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
        .ok_or(PrepareTextError::InvalidRequest)?;
    Ok(TextPrepareRequest::Literal(LiteralTextPrepare {
        account_ref,
        identifier,
        text,
        request_id,
    }))
}

#[derive(PartialEq, Eq)]
struct LiteralBinding {
    source: String,
    account_ref: String,
    peer_id: String,
    route: String,
    key: String,
    peer: Value,
}

fn observe_literal_binding(
    tx: &Connection,
    owner: &AdmittedOwner<'_>,
    request: &LiteralTextPrepare<'_>,
) -> Result<LiteralBinding, PrepareTextError> {
    let row: Option<(String, i64, i64, bool)> = tx
        .query_row(
            "SELECT provider,enabled,can_reply,credential_ref='sms-native:default' COLLATE BINARY
         FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY",
            params![owner.user_id(), request.account_ref],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((provider, enabled, reply, native_sms)) = row else {
        return Err(PrepareTextError::AccountUnavailable);
    };
    if enabled == 0 || reply == 0 {
        return Err(PrepareTextError::AccountUnavailable);
    }
    let provider = provider.trim_matches(python_space).to_ascii_lowercase();
    if !matches!(provider.as_str(), "sms" | "whatsapp") {
        return Err(PrepareTextError::Unsupported);
    }
    let peer = userio_core::contact_projection::project_literal_contact(
        &provider,
        request.account_ref,
        request.identifier,
    )
    .map_err(|_| PrepareTextError::InvalidRequest)?;
    let source = peer["channel"]
        .as_str()
        .ok_or(PrepareTextError::Changed)?
        .to_owned();
    let peer_id = peer["peer_id"]
        .as_str()
        .ok_or(PrepareTextError::Changed)?
        .to_owned();
    let route = peer["route_id"]
        .as_str()
        .ok_or(PrepareTextError::Changed)?
        .to_owned();
    let key =
        userio_core::peer_identity::conversation_key(userio_core::peer_identity::PeerLexemes {
            source: &source,
            account_ref: request.account_ref,
            peer_id: &peer_id,
            sender: &peer_id,
            sender_folded: &peer_id,
            telegram_numeric_peer: false,
            native_sms,
        });
    Ok(LiteralBinding {
        source,
        account_ref: request.account_ref.to_owned(),
        peer_id,
        route,
        key,
        peer,
    })
}

#[derive(Debug, PartialEq, Eq)]
struct ExistingLiteralChat {
    id: String,
    source: String,
    account_ref: String,
    peer_id: String,
    kind: String,
    route: String,
}
fn literal_chat_by_key(
    tx: &Connection,
    owner: &AdmittedOwner<'_>,
    key: &str,
) -> Result<Option<ExistingLiteralChat>, PrepareTextError> {
    Ok(tx.query_row(
        "SELECT id,source,account_ref,peer_id,conversation_kind,route_id FROM main.conversations
         WHERE user_id=?1 COLLATE BINARY AND conversation_key=?2 COLLATE BINARY",
        params![owner.user_id(),key],|r|Ok(ExistingLiteralChat{id:r.get(0)?,source:r.get(1)?,account_ref:r.get(2)?,peer_id:r.get(3)?,kind:r.get(4)?,route:r.get(5)?}),
    ).optional()?)
}
fn exact_literal_chat(
    tx: &Connection,
    owner: &AdmittedOwner<'_>,
    binding: &LiteralBinding,
    id: &str,
) -> Result<(), PrepareTextError> {
    let expected = ExistingLiteralChat {
        id: id.into(),
        source: binding.source.clone(),
        account_ref: binding.account_ref.clone(),
        peer_id: binding.peer_id.clone(),
        kind: "direct".into(),
        route: binding.route.clone(),
    };
    if literal_chat_by_key(tx, owner, &binding.key)?.as_ref() != Some(&expected) {
        return Err(PrepareTextError::BindingChanged);
    }
    let canonical =
        lookup_conversation_identity(tx, owner, id)?.ok_or(PrepareTextError::BindingChanged)?;
    if canonical.id != id
        || canonical.source != binding.source
        || canonical.account_ref != binding.account_ref
        || canonical.peer_id != binding.peer_id
    {
        return Err(PrepareTextError::BindingChanged);
    }
    Ok(())
}
fn ensure_literal_chat(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    binding: &LiteralBinding,
    now: f64,
) -> Result<String, PrepareTextError> {
    if !now.is_finite() {
        return Err(PrepareTextError::InvalidRequest);
    }
    let id = if let Some(row) = literal_chat_by_key(tx, owner, &binding.key)? {
        // Preserve the actual known canonical chat. Legacy fills empty
        // metadata; do not silently remap a conflicting selected account,
        // peer, route or non-direct conversation.
        if row.source != binding.source
            || (!row.account_ref.is_empty() && row.account_ref != binding.account_ref)
            || (!row.peer_id.is_empty() && row.peer_id != binding.peer_id)
            || (!row.route.is_empty() && row.route != binding.route)
            || !matches!(row.kind.as_str(), "" | "unknown" | "direct")
        {
            return Err(PrepareTextError::BindingChanged);
        }
        if row.account_ref.is_empty()
            || row.peer_id.is_empty()
            || row.route.is_empty()
            || row.kind != "direct"
        {
            if tx.execute("UPDATE main.conversations SET account_ref=?1,peer_id=?2,conversation_kind='direct',
                route_id=CASE WHEN route_id='' THEN ?3 ELSE route_id END
                WHERE user_id=?4 COLLATE BINARY AND id=?5 COLLATE BINARY AND conversation_key=?6 COLLATE BINARY
                AND source=?7 COLLATE BINARY AND account_ref=?8 COLLATE BINARY AND peer_id=?9 COLLATE BINARY
                AND conversation_kind=?10 COLLATE BINARY AND route_id=?11 COLLATE BINARY",
                params![binding.account_ref,binding.peer_id,binding.route,owner.user_id(),row.id,binding.key,row.source,row.account_ref,row.peer_id,row.kind,row.route])?!=1 {
                return Err(PrepareTextError::BindingChanged);
            }
        }
        row.id
    } else {
        let digest = format!(
            "{:x}",
            Sha256::digest(format!("{}\0{}", owner.user_id(), binding.key).as_bytes())
        );
        let id = format!("conv_{}", &digest[..24]);
        if tx.execute("INSERT INTO main.conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,account_ref,peer_id,conversation_kind)
            VALUES(?1,?2,?3,?4,?5,?6,NULL,'approve',?7,?8,?6,'direct')",
            params![owner.user_id(),id,binding.key,binding.route,binding.source,binding.peer_id,now,binding.account_ref])?!=1 {
            return Err(PrepareTextError::Changed);
        }
        id
    };
    exact_literal_chat(tx, owner, binding, &id)?;
    Ok(id)
}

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
pub(crate) fn verify_committed_plain_prepare(tx:&Transaction<'_>,owner:&AdmittedOwner<'_>,request:&KnownTextPrepare<'_>,now:f64)->Result<Value,PrepareTextError>{
    if !tx.is_readonly("main")?||!tx.query_row("PRAGMA query_only",[],|row|row.get::<_,bool>(0))?{return Err(PrepareTextError::Changed);}
    let id=manual_draft_id(owner.user_id(),request.request_id);
    if read_existing(tx,owner,&id)?.is_none(){return Err(PrepareTextError::Changed);}
    apply_admitted_prepare(tx,owner,request,now)
}

pub(crate) fn direct_prepare_error(db:&Connection,owner:&AdmittedOwner<'_>,request:&KnownTextPrepare<'_>,error:&PrepareTextError)->&'static str{
    match error{
        PrepareTextError::BindingChanged=>{
            match lookup_conversation_identity(db,owner,request.conversation_id){
                Ok(None)=>"conversation_not_found",
                Ok(Some(chat)) if request.account_ref.is_some_and(|a|!a.is_empty()&&a!=chat.account_ref)=>"contact_account_conflict",
                _=>"conversation_binding_changed",
            }
        },
        PrepareTextError::AccountUnavailable=>{
            let chat=lookup_conversation_identity(db,owner,request.conversation_id).ok().flatten();
            if let Some(chat)=chat {
                if chat.account_ref.is_empty(){return "contact_account_required";}
                match db.query_row("SELECT enabled,can_reply FROM main.provider_accounts WHERE user_id=?1 AND id=?2 COLLATE BINARY",params![owner.user_id(),chat.account_ref],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?))).optional(){
                    Ok(None)=>"contact_account_not_found",
                    Ok(Some((0,_)))=>"contact_account_disabled",
                    Ok(Some((_,0)))=>"contact_account_not_reply_capable",
                    _=>"contact_account_unavailable",
                }
            }else{"contact_account_not_found"}
        },
        PrepareTextError::RequestConflict=>"Этот запрос уже относится к другому сообщению",
        PrepareTextError::MediaConflict=>"draft_media_conflict",
        PrepareTextError::InFlight=>"Результат отправки уточняется. Не отправляйте это сообщение повторно.",
        PrepareTextError::Unsupported=>"prepare_unsupported",
        _=>"draft_prepare_unavailable",
    }
}

fn apply_admitted_text_prepare(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    request: &TextPrepareRequest<'_>,
    now: f64,
) -> Result<Value, PrepareTextError> {
    match request {
        TextPrepareRequest::Known(known) => apply_admitted_prepare(tx, owner, known, now),
        TextPrepareRequest::Literal(literal) => {
            let binding = observe_literal_binding(tx, owner, literal)?;
            let id = ensure_literal_chat(tx, owner, &binding, now)?;
            let known = KnownTextPrepare {
                conversation_id: &id,
                account_ref: Some(literal.account_ref),
                text: literal.text,
                request_id: literal.request_id,
            };
            let mut response = apply_admitted_prepare(tx, owner, &known, now)?;
            if observe_literal_binding(tx, owner, literal)? != binding {
                return Err(PrepareTextError::BindingChanged);
            }
            exact_literal_chat(tx, owner, &binding, &id)?;
            if response["conversation_id"].as_str() != Some(id.as_str())
                || response["peer"] != Value::Null
            {
                return Err(PrepareTextError::Changed);
            }
            response["peer"] = binding.peer;
            Ok(response)
        }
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
mod tests {
    use super::*;
    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../tests/fixtures/draft_prepare_storage.sql"))
            .unwrap();
        db
    }
    fn primary_fixture() -> Connection {
        let db = fixture();
        db.execute_batch("ALTER TABLE conversations ADD COLUMN peer_id TEXT NOT NULL DEFAULT 'peer';
          UPDATE conversations SET source='telegram';
          INSERT INTO conversations VALUES('fictional-other','foreign-chat','fixture-account','telegram','other-peer');
          CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
          INSERT INTO phone_conversation_aliases VALUES('fictional-owner','alias','fixture-chat');
          CREATE TABLE provider_accounts(user_id TEXT NOT NULL,id TEXT NOT NULL,enabled INTEGER NOT NULL,can_reply INTEGER NOT NULL,PRIMARY KEY(user_id,id));
          INSERT INTO provider_accounts VALUES('fictional-owner','fixture-account',1,1),('fictional-other','fixture-account',1,1);
          CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
          INSERT INTO user_preferences VALUES('fictional-owner','capability:send','1',1);
          CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
          INSERT INTO users VALUES('fictional-owner','fixture','owner'),('fictional-other','other','user');
          CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
          INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
          CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
          CREATE TABLE draft_formatting(user_id TEXT,draft_id TEXT,entities TEXT,PRIMARY KEY(user_id,draft_id));
          CREATE TABLE vk_web_files(user_id TEXT,draft_id TEXT,upload_id TEXT);
          CREATE TABLE max_web_files(user_id TEXT,draft_id TEXT,upload_id TEXT);
          CREATE TABLE draft_reply_origins(user_id TEXT,draft_id TEXT,PRIMARY KEY(user_id,draft_id));
          CREATE TABLE draft_context_snapshots(user_id TEXT,draft_id TEXT,PRIMARY KEY(user_id,draft_id));
          CREATE TABLE workspace_triage(user_id TEXT,event_seq INTEGER,draft_ids_json TEXT,selected_draft_id TEXT,send_state TEXT,PRIMARY KEY(user_id,event_seq));").unwrap();
        for (id, bearer, scope) in [
            ("id-full", "synthetic-full", "full_access"),
            ("id-ro", "synthetic-ro", "read_only"),
        ] {
            db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,'fictional-owner',?2,'personal','access',?3,50)",
              params![id,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
        }
        db
    }
    fn count(db: &Connection) -> i64 {
        db.query_row("SELECT count(*) FROM drafts", [], |row| row.get(0))
            .unwrap()
    }
    #[test]
    fn actual_known_chat_primary_prepare_retries_exact_owner_draft() {
        let read = primary_fixture();
        let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
            .unwrap()
            .unwrap();
        let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
            .unwrap()
            .unwrap();
        let ro = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
            .unwrap()
            .unwrap();
        let args = serde_json::json!({"conversation_id":"alias","text":"  fictional text \n","request_id":"fictional-request"});
        let mut writer = primary_fixture();
        assert!(apply_primary_stored_prepare_request(
            &mut writer,
            "synthetic-ro",
            &ro,
            &ro,
            &args,
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_prepare_request(&mut writer,"synthetic-full",&outer,&inner,&serde_json::json!({"conversation_id":"foreign-chat","text":"fictional text","request_id":"fictional-request"}),||10.).is_err());
        assert!(apply_primary_stored_prepare_request(&mut writer,"synthetic-full",&outer,&inner,&serde_json::json!({"conversation_id":"fixture-chat","account_ref":"foreign-account","text":"fictional text","request_id":"fictional-request"}),||10.).is_err());
        writer
            .execute_batch(
                "UPDATE provider_accounts SET can_reply=0 WHERE user_id='fictional-owner'",
            )
            .unwrap();
        assert!(apply_primary_stored_prepare_request(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        writer
            .execute_batch(
                "UPDATE provider_accounts SET can_reply=1 WHERE user_id='fictional-owner'",
            )
            .unwrap();
        let mut times = [10., 50.].into_iter();
        assert!(apply_primary_stored_prepare_request(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || times.next().unwrap()
        )
        .is_err());
        assert_eq!(count(&writer), 0);
        let first = apply_primary_stored_prepare_request(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 10.,
        )
        .unwrap();
        assert_eq!(first["conversation_id"], "fixture-chat");
        assert_eq!(first["body"], "fictional text");
        assert_eq!(first["approval_required"], true);
        assert_eq!(first["sent"], false);
        assert_eq!(first["expected_attachments"], serde_json::json!([]));
        assert_eq!(count(&writer), 1);
        let retry = apply_primary_stored_prepare_request(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 11.,
        )
        .unwrap();
        assert_eq!(retry, first);
        assert_eq!(count(&writer), 1);
        let created: f64 = writer
            .query_row("SELECT created_at FROM drafts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(created, 10.);
        let changed = serde_json::json!({"conversation_id":"alias","text":"changed","request_id":"fictional-request"});
        assert!(apply_primary_stored_prepare_request(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &changed,
            || 12.
        )
        .is_err());
        assert_eq!(count(&writer), 1);
    }
    #[test]
    fn actual_configured_prepare_account_change_and_attachment_conflict_roll_back() {
        let read_db = primary_fixture();
        read_db.execute_batch("PRAGMA query_only=ON").unwrap();
        let read = crate::ReadStore {
            connection: read_db,
        };
        let policy =
            crate::auth_startup_config::fictional_auth_startup("synthetic-service", "").unwrap();
        let raw = "Bearer synthetic-service";
        let outer = read
            .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
            .unwrap();
        let inner = read
            .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
            .unwrap();
        let args = serde_json::json!({"conversation_id":"alias","text":"fictional text","request_id":"fictional-request"});
        let mut writer = primary_fixture();
        writer.execute_batch("CREATE TRIGGER revoke_account AFTER INSERT ON drafts BEGIN UPDATE provider_accounts SET enabled=0 WHERE user_id=NEW.user_id; END").unwrap();
        assert!(apply_primary_configured_prepare_request(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        assert_eq!(count(&writer), 0);
        writer.execute_batch("DROP TRIGGER revoke_account").unwrap();
        let first = apply_primary_configured_prepare_request(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &args,
            || 10.,
        )
        .unwrap();
        writer
            .execute(
                "INSERT INTO max_web_files VALUES('fictional-owner',?,'upload')",
                [first["draft_id"].as_str().unwrap()],
            )
            .unwrap();
        assert!(apply_primary_configured_prepare_request(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &args,
            || 11.
        )
        .is_err());
        assert_eq!(count(&writer), 1);
    }
    #[test]
    fn actual_primary_status_expires_same_owner_and_prepare_replays_only_after_expiry() {
        let read = primary_fixture();
        read.execute_batch("UPDATE api_tokens SET expires_at=NULL")
            .unwrap();
        let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
            .unwrap()
            .unwrap();
        let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
            .unwrap()
            .unwrap();
        let args = json!({"conversation_id":"alias","text":"fictional text","request_id":"fictional-request"});
        let status = json!({"conversation_id":"alias","request_id":"fictional-request"});
        let mut writer = primary_fixture();
        writer
            .execute_batch("UPDATE api_tokens SET expires_at=NULL")
            .unwrap();
        let first = apply_primary_stored_prepare_request(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 10.,
        )
        .unwrap();
        writer.execute_batch("INSERT INTO drafts VALUES('fictional-other','foreign-old','foreign-chat','foreign','proposed',10,NULL,'[]');
          INSERT INTO drafts VALUES('fictional-owner','leased','fixture-chat','leased','proposed',10,NULL,'[]');
          INSERT INTO workspace_triage VALUES('fictional-owner',1,'[\"leased\"]','leased','sending');").unwrap();
        let before = crate::primary_draft_status::apply_primary_stored_status_request(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &status,
            || 11.,
        )
        .unwrap();
        assert_eq!(
            before,
            json!({"ok":true,"draft":{"state":"present","id":first["draft_id"],"conversation_id":"fixture-chat","body":"fictional text","status":"proposed","receipt":null,"attachment_upload_ids":[]}})
        );
        let expired = crate::primary_draft_status::apply_primary_stored_status_request(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &status,
            || 259210.,
        )
        .unwrap();
        assert_eq!(expired, json!({"ok":true,"draft":{"state":"absent"}}));
        assert_eq!(count(&writer), 2);
        let replay = apply_primary_stored_prepare_request(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 259210.,
        )
        .unwrap();
        assert_eq!(replay, first);
        let at: f64 = writer
            .query_row(
                "SELECT created_at FROM drafts WHERE user_id='fictional-owner' AND id=?",
                [replay["draft_id"].as_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(at, 259210.);
        let foreign_exists:bool=writer.query_row("SELECT EXISTS(SELECT 1 FROM drafts WHERE user_id='fictional-other' AND id='foreign-old')",[],|r|r.get(0)).unwrap();
        assert!(foreign_exists);
        let leased_exists:bool=writer.query_row("SELECT EXISTS(SELECT 1 FROM drafts WHERE user_id='fictional-owner' AND id='leased')",[],|r|r.get(0)).unwrap();
        assert!(leased_exists);
        // Direct prepare (without a status preceding it) also expires stale
        // existing rows before replaying the same request ID.
        let again = apply_primary_stored_prepare_request(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 518410.,
        )
        .unwrap();
        assert_eq!(again, first);
        let at: f64 = writer
            .query_row(
                "SELECT created_at FROM drafts WHERE id=?",
                [again["draft_id"].as_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(at, 518410.);
    }
    #[test]
    fn actual_configured_status_preserves_raw_receipt_uploads_and_foreign_chat_refusal() {
        let read_db = primary_fixture();
        read_db.execute_batch("PRAGMA query_only=ON").unwrap();
        let read = crate::ReadStore {
            connection: read_db,
        };
        let policy =
            crate::auth_startup_config::fictional_auth_startup("synthetic-service", "").unwrap();
        let raw = "Bearer synthetic-service";
        let outer = read
            .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
            .unwrap();
        let inner = read
            .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
            .unwrap();
        let mut writer = primary_fixture();
        writer.execute_batch("INSERT INTO conversations VALUES('fictional-owner','other-chat','fixture-account','telegram','other');
          INSERT INTO drafts VALUES('fictional-owner','stored','fixture-chat','body','approved',1,'opaque-receipt','[\"direct\"]');
          INSERT INTO vk_web_files VALUES('fictional-owner','stored','vk');
          INSERT INTO max_web_files VALUES('fictional-owner','stored','max');
          INSERT INTO drafts VALUES('fictional-other','missing','foreign-chat','foreign','approved',1,'foreign-receipt','[]');").unwrap();
        let request = |chat, id| json!({"conversation_id":chat,"draft_id":id});
        let run = |writer: &mut Connection, args: &Value| {
            crate::primary_draft_status::apply_primary_configured_status_request(
                writer,
                &policy,
                raw,
                &read,
                &outer,
                &inner,
                args,
                || 10.,
            )
            .unwrap()
        };
        assert_eq!(
            run(&mut writer, &request("alias", "stored")),
            json!({"ok":true,"draft":{"state":"present","id":"stored","conversation_id":"fixture-chat","body":"body","status":"approved","receipt":"opaque-receipt","attachment_upload_ids":["direct","vk","max"]}})
        );
        assert_eq!(
            run(&mut writer, &request("other-chat", "stored")),
            json!({"ok":false,"error":"draft_not_found"})
        );
        assert_eq!(
            run(&mut writer, &request("foreign-chat", "missing")),
            json!({"ok":false,"error":"conversation_not_found"})
        );
        assert_eq!(
            run(&mut writer, &request("alias", "missing")),
            json!({"ok":true,"draft":{"state":"absent"}})
        );
    }
    fn prepare(db: &mut Connection) -> Result<PreparedTextDraft, PrepareTextError> {
        let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
        prepare_text_draft(
            db,
            &owner,
            "fixture-draft",
            "fixture-chat",
            "fixture-account",
            "fixture",
            "fictional text",
            123.0,
        )
    }

    #[test]
    fn exact_insert_retry_and_receipt_without_foreign_mutation() {
        let mut db = fixture();
        db.execute("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at) VALUES ('foreign','fixture-draft','other','foreign body','approved',1)", []).unwrap();
        assert_eq!(
            prepare(&mut db).unwrap(),
            PreparedTextDraft {
                status: "proposed".into(),
                receipt: "".into(),
                created: true,
            }
        );
        assert!(!prepare(&mut db).unwrap().created);
        db.execute("UPDATE drafts SET status='approved',outbox_receipt='fixture-receipt' WHERE user_id='fictional-owner'", []).unwrap();
        assert_eq!(
            prepare(&mut db).unwrap(),
            PreparedTextDraft {
                status: "approved".into(),
                receipt: "fixture-receipt".into(),
                created: false,
            }
        );
        let (body, count): (String, i64) = (
            db.query_row("SELECT body FROM drafts WHERE user_id='foreign'", [], |r| {
                r.get(0)
            })
            .unwrap(),
            db.query_row("SELECT count(*) FROM drafts", [], |r| r.get(0))
                .unwrap(),
        );
        assert_eq!((body.as_str(), count), ("foreign body", 2));
    }

    #[test]
    fn media_body_and_inflight_conflicts_preserve_record() {
        let mut db = fixture();
        prepare(&mut db).unwrap();
        db.execute("UPDATE drafts SET media_ids='[1]',body='changed'", [])
            .unwrap();
        assert!(matches!(
            prepare(&mut db),
            Err(PrepareTextError::MediaConflict)
        ));
        db.execute("UPDATE drafts SET media_ids='[]'", []).unwrap();
        assert!(matches!(
            prepare(&mut db),
            Err(PrepareTextError::RequestConflict)
        ));
        db.execute(
            "UPDATE drafts SET body='fictional text',status='sending'",
            [],
        )
        .unwrap();
        assert!(matches!(prepare(&mut db), Err(PrepareTextError::InFlight)));
        let status: String = db
            .query_row("SELECT status FROM drafts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(status, "sending");
        db.execute("UPDATE conversations SET account_ref='different'", [])
            .unwrap();
        assert!(matches!(
            prepare(&mut db),
            Err(PrepareTextError::BindingChanged)
        ));
    }

    #[test]
    fn commit_failure_rolls_back() {
        let mut db = fixture();
        db.execute_batch("CREATE TABLE parent(id INTEGER PRIMARY KEY); CREATE TABLE deferred(child INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED); CREATE TRIGGER fail_commit AFTER INSERT ON drafts BEGIN INSERT INTO deferred VALUES (1); END;").unwrap();
        assert!(matches!(
            prepare(&mut db),
            Err(PrepareTextError::Storage(_))
        ));
        let count: i64 = db
            .query_row("SELECT count(*) FROM drafts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}
