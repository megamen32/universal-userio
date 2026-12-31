//! Private composition for the exact ordinary detail envelope only when the
//! required post-expiry stored facts and enrichment are complete.
//! No route, status 200, expiry/write, provider, audio, ACK, download or grant.
//! The complete variant is not itself HTTP admission.
use super::{
    enriched_history_in_snapshot, enriched_mcp_history_in_snapshot, require_read,
    AdmittedOrdinaryHistory, EnrichedStoredHistory, OrdinaryEnrichmentError,
};
use crate::{
    call_audio_projection::eligible_message, pending_draft_list::CompletedPendingDraftExpiry,
    ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Value};

#[derive(Debug)]
enum CompletionError {
    Stored(OrdinaryEnrichmentError),
    MissingCurrentExpiry,
    ExpiryRequestOrScopeMismatch,
}

impl From<OrdinaryEnrichmentError> for CompletionError {
    fn from(error: OrdinaryEnrichmentError) -> Self {
        Self::Stored(error)
    }
}

/// A just-completed existing owner-wide expiry receipt must be bound to
/// the exact immutable admitted request. No production constructor; fixture
/// tests may assemble the already observed post-expiry state. Consume it
/// once in this method; no claim of cross-connection atomic expiry.
struct CurrentOrdinaryExpiry<'f, 'a, 'r> {
    request: &'f AdmittedOrdinaryHistory<'a, 'r>,
    completed: CompletedPendingDraftExpiry<'a>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MissingEnrichment {
    AllDraftDetails,
    TelegramEditCapability,
    CallAudio,
}

/// Immutable identity of the selected store and admitted request. Only the
/// actual completed snapshot path below creates it; no claimed owner field.
struct EffectBinding<'s, 'f, 'a, 'r> {
    store: &'s ReadStore,
    request: &'f AdmittedOrdinaryHistory<'a, 'r>,
}

impl std::fmt::Debug for EffectBinding<'_, '_, '_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BoundOrdinaryEffects")
    }
}

#[derive(Debug)]
enum OrdinaryCompletion<'s, 'f, 'a, 'r> {
    Missing,
    UnsupportedPhone,
    /// Real stored slice, explicitly incomplete. Never serialized as a
    /// legacy response or silently filled with missing facts.
    Partial {
        header: Value,
        messages: Vec<Value>,
        drafts: Option<Vec<Value>>,
        missing: Vec<MissingEnrichment>,
        binding: EffectBinding<'s, 'f, 'a, 'r>,
    },
    /// Exact legacy envelope for complete stored drafts and no
    /// applicable provider/audio enrichment. Still not a public route.
    Complete(Value),
}

impl ReadStore {
    fn complete_ordinary_history<'s, 'f, 'a, 'r>(
        &'s self,
        admitted: &'f AdmittedOrdinaryHistory<'a, 'r>,
        expiry: Option<CurrentOrdinaryExpiry<'f, 'a, 'r>>,
    ) -> Result<OrdinaryCompletion<'s, 'f, 'a, 'r>, CompletionError> {
        // Legacy detail requires read admission and completes owner-wide
        // expiry even before determining the conversation is missing.
        require_read(admitted)?;
        let expiry = expiry.ok_or(CompletionError::MissingCurrentExpiry)?;
        if !std::ptr::eq(admitted, expiry.request)
            || !expiry.completed.matches(admitted.owner, self)
        {
            return Err(CompletionError::ExpiryRequestOrScopeMismatch);
        }
        let snapshot = self
            .connection
            .unchecked_transaction()
            .map_err(OrdinaryEnrichmentError::from)?;
        let result = match enriched_history_in_snapshot(&snapshot, admitted)? {
            EnrichedStoredHistory::Missing => OrdinaryCompletion::Missing,
            EnrichedStoredHistory::UnsupportedPhone => OrdinaryCompletion::UnsupportedPhone,
            EnrichedStoredHistory::Stored {
                mut header,
                messages,
            } => {
                let id = header["id"]
                    .as_str()
                    .ok_or(OrdinaryEnrichmentError::InvalidStoredFacts)?;
                let source = header["source"]
                    .as_str()
                    .ok_or(OrdinaryEnrichmentError::InvalidStoredFacts)?;

                // Resolve once using the already-selected canonical conversation.
                // All retained statuses and events are from this same snapshot.
                let drafts = draft_details::read_all(&snapshot, admitted.owner, id)?;
                let mut missing = Vec::new();
                if drafts.is_none() {
                    missing.push(MissingEnrichment::AllDraftDetails);
                }
                // The legacy handler adds can_edit even when the answer is
                // false. Without its actual verified capability/support
                // outcome, do not manufacture false or omit the required field.
                if source == "telegram" && !messages.is_empty() {
                    missing.push(MissingEnrichment::TelegramEditCapability);
                }
                // Reuse the reviewed exact legacy audio eligibility predicate.
                // Eligible rows need an observed recording outcome, not a
                // guessed absence.
                if messages
                    .iter()
                    .any(|message| eligible_message(source, message))
                {
                    missing.push(MissingEnrichment::CallAudio);
                }
                if !missing.is_empty() {
                    OrdinaryCompletion::Partial {
                        header,
                        messages,
                        drafts,
                        missing,
                        binding: EffectBinding {
                            store: self,
                            request: admitted,
                        },
                    }
                } else {
                    let object = header
                        .as_object_mut()
                        .ok_or(OrdinaryEnrichmentError::InvalidStoredFacts)?;
                    if object
                        .insert("messages".to_owned(), json!(messages))
                        .is_some()
                        || object
                            .insert(
                                "drafts".to_owned(),
                                json!(drafts.ok_or(OrdinaryEnrichmentError::InvalidStoredFacts)?),
                            )
                            .is_some()
                    {
                        return Err(OrdinaryEnrichmentError::InvalidStoredFacts.into());
                    }
                    OrdinaryCompletion::Complete(header)
                }
            }
        };
        snapshot.commit().map_err(OrdinaryEnrichmentError::from)?;
        Ok(result)
    }
}

#[derive(Debug)]
pub(crate) enum ConversationGetError {
    Admission(crate::primary_write_transaction::PrimaryWriteError),
    Storage(rusqlite::Error),
    Unavailable,
    Invalid,
}
impl From<crate::primary_write_transaction::PrimaryWriteError> for ConversationGetError {
    fn from(error: crate::primary_write_transaction::PrimaryWriteError) -> Self {
        Self::Admission(error)
    }
}
impl From<rusqlite::Error> for ConversationGetError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
pub(crate) fn parse_conversation_get(args: &Value) -> Result<(&str, bool), ConversationGetError> {
    let fields = args.as_object().ok_or(ConversationGetError::Invalid)?;
    if fields
        .keys()
        .any(|k| !matches!(k.as_str(), "conversation_id" | "ignored_chats"))
    {
        return Err(ConversationGetError::Invalid);
    }
    let id = fields
        .get("conversation_id")
        .and_then(Value::as_str)
        .map(|s| {
            s.trim_matches(|c: char| c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c))
        })
        .filter(|s| !s.is_empty())
        .ok_or(ConversationGetError::Invalid)?;
    let mut ignored = false;
    if let Some(value) = fields.get("ignored_chats") {
        let values = value
            .as_array()
            .filter(|v| v.len() <= 100)
            .ok_or(ConversationGetError::Invalid)?;
        for value in values {
            let chat = value
                .as_str()
                .map(|s| {
                    s.trim_matches(|c: char| {
                        c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c)
                    })
                })
                .filter(|s| !s.is_empty())
                .ok_or(ConversationGetError::Invalid)?;
            ignored |= chat == id;
        }
    }
    Ok((id, ignored))
}
fn empty_conversation() -> Value {
    json!({"ok":true,"conversation":null})
}
/// Direct HTTP projection only after the actual retained owner-wide expiry.
/// Preserve raw REST envelope, never attach MCP-only task associations.
pub(crate) fn direct_http_ordinary_projection(store:&ReadStore,owner:&crate::AdmittedOwner<'_>,id:&str)->Result<Option<Value>,ConversationGetError>{
    let snapshot=store.connection.unchecked_transaction()?;
    if !snapshot.is_readonly("main")? || !snapshot.query_row("PRAGMA query_only",[],|r|r.get::<_,bool>(0))? {return Err(ConversationGetError::Unavailable);}
    let admitted=AdmittedOrdinaryHistory{owner,read:crate::workspace_chat_policy::ReadCapabilityFact::Enabled,raw_conversation_id:id};
    let result=match enriched_mcp_history_in_snapshot(&snapshot,&admitted).map_err(|_|ConversationGetError::Unavailable)?{
        EnrichedStoredHistory::Missing=>None,
        EnrichedStoredHistory::UnsupportedPhone=>return Err(ConversationGetError::Unavailable),
        EnrichedStoredHistory::Stored{mut header,mut messages}=>{
            let canonical=header["id"].as_str().ok_or(ConversationGetError::Unavailable)?.to_owned();
            let source=header["source"].as_str().ok_or(ConversationGetError::Unavailable)?;
            if messages.iter().any(|message|eligible_message(source,message)){return Err(ConversationGetError::Unavailable);}
            if source=="telegram"{
                // The exact pure eligibility predicate proves false without an
                // edit capability observation only when the message cannot be
                // edited regardless of provider. Eligible outgoing rows wait
                // for the actual selected provider receipt, never guess false.
                for message in &mut messages{
                    if effect_gate::edit_allowed(message,true){return Err(ConversationGetError::Unavailable);}
                    if message.as_object_mut().ok_or(ConversationGetError::Unavailable)?.insert("can_edit".into(),json!(false)).is_some(){return Err(ConversationGetError::Unavailable);}
                }
            }
            let drafts=draft_details::read_all(&snapshot,owner,&canonical).map_err(|_|ConversationGetError::Unavailable)?.ok_or(ConversationGetError::Unavailable)?;
            let fields=header.as_object_mut().ok_or(ConversationGetError::Unavailable)?;
            if fields.insert("messages".into(),json!(messages)).is_some()||fields.insert("drafts".into(),json!(drafts)).is_some(){return Err(ConversationGetError::Unavailable);}
            Some(header)
        }
    };
    if !crate::primary_write_transaction::operation_capability_enabled(&snapshot,owner.user_id(),crate::primary_write_transaction::PrimaryWriteOperation::ConversationGet)?{return Err(crate::primary_write_transaction::PrimaryWriteError::ReadDisabled.into());}
    snapshot.commit()?;
    Ok(result)
}
/// Exact legacy create_conversation() response, not GET's additional
/// can_edit/provider or MCP task association metadata. The caller has
/// already retained the direct write/read admission and owner-wide expiry.
/// Include phone stored history, which is a local read in this route.
pub(crate) fn direct_local_created_projection_in_snapshot(
    db:&Connection,owner:&crate::AdmittedOwner<'_>,id:&str,
)->Result<Option<Value>,ConversationGetError>{
    if db.is_autocommit()||!crate::primary_write_transaction::operation_capability_enabled(
        db,owner.user_id(),crate::primary_write_transaction::PrimaryWriteOperation::ConversationGet)?{
        return Err(crate::primary_write_transaction::PrimaryWriteError::ReadDisabled.into());
    }
    let admitted=AdmittedOrdinaryHistory{owner,read:crate::workspace_chat_policy::ReadCapabilityFact::Enabled,raw_conversation_id:id};
    let result=match enriched_mcp_history_in_snapshot(db,&admitted).map_err(|_|ConversationGetError::Unavailable)?{
        EnrichedStoredHistory::Missing=>None,
        EnrichedStoredHistory::UnsupportedPhone=>return Err(ConversationGetError::Unavailable),
        EnrichedStoredHistory::Stored{mut header,messages}=>{
            let canonical=header["id"].as_str().ok_or(ConversationGetError::Unavailable)?.to_owned();
            let drafts=draft_details::read_all(db,owner,&canonical).map_err(|_|ConversationGetError::Unavailable)?.ok_or(ConversationGetError::Unavailable)?;
            let fields=header.as_object_mut().ok_or(ConversationGetError::Unavailable)?;
            if fields.insert("messages".into(),json!(messages)).is_some()||fields.insert("drafts".into(),json!(drafts)).is_some(){return Err(ConversationGetError::Unavailable);}
            Some(header)
        }
    };
    if !crate::primary_write_transaction::operation_capability_enabled(db,owner.user_id(),crate::primary_write_transaction::PrimaryWriteOperation::ConversationGet)?{
        return Err(crate::primary_write_transaction::PrimaryWriteError::ReadDisabled.into());
    }
    Ok(result)
}
fn ordinary_projection(
    store: &ReadStore,
    owner: &crate::AdmittedOwner<'_>,
    id: &str,
    operation: crate::primary_write_transaction::PrimaryWriteOperation,
) -> Result<Value, ConversationGetError> {
    use crate::workspace_chat_policy::ReadCapabilityFact;
    let snapshot = store.connection.unchecked_transaction()?;
    if !snapshot.is_readonly("main")?
        || !snapshot.query_row("PRAGMA query_only", [], |r| r.get::<_, bool>(0))?
    {
        return Err(ConversationGetError::Unavailable);
    }
    let admitted = AdmittedOrdinaryHistory {
        owner,
        read: ReadCapabilityFact::Enabled,
        raw_conversation_id: id,
    };
    let result = match enriched_mcp_history_in_snapshot(&snapshot, &admitted)
        .map_err(|_| ConversationGetError::Unavailable)?
    {
        EnrichedStoredHistory::Missing => empty_conversation(),
        EnrichedStoredHistory::UnsupportedPhone => return Err(ConversationGetError::Unavailable),
        EnrichedStoredHistory::Stored {
            mut header,
            mut messages,
        } => {
            let canonical = header["id"]
                .as_str()
                .ok_or(ConversationGetError::Unavailable)?
                .to_owned();
            let drafts = draft_details::read_all(&snapshot, owner, &canonical)
                .map_err(|_| ConversationGetError::Unavailable)?
                .ok_or(ConversationGetError::Unavailable)?;
            // MCP does not add the independent HTTP-only can_edit/audio
            // fields. Attach actual task reply evidence for incoming messages.
            for message in &mut messages {
                if message["direction"] != "incoming" {
                    continue;
                }
                let source = message["source"]
                    .as_str()
                    .ok_or(ConversationGetError::Unavailable)?;
                let message_id = message["message_id"]
                    .as_str()
                    .ok_or(ConversationGetError::Unavailable)?;
                if message_id.is_empty() {
                    continue;
                }
                if let Some(association) = store
                    .primary_conversation_message_association_in_snapshot(
                        owner, source, message_id, &canonical, &snapshot,
                    )
                    .map_err(|_| ConversationGetError::Unavailable)?
                {
                    message
                        .as_object_mut()
                        .ok_or(ConversationGetError::Unavailable)?
                        .insert("task_reply_association".into(), association);
                }
            }
            let fields = header
                .as_object_mut()
                .ok_or(ConversationGetError::Unavailable)?;
            if fields.insert("messages".into(), json!(messages)).is_some()
                || fields.insert("drafts".into(), json!(drafts)).is_some()
            {
                return Err(ConversationGetError::Unavailable);
            }
            json!({"ok":true,"conversation":header})
        }
    };
    if !crate::primary_write_transaction::operation_capability_enabled(
        &snapshot,
        owner.user_id(),
        operation,
    )? {
        return Err(crate::primary_write_transaction::PrimaryWriteError::ReadDisabled.into());
    }
    snapshot.commit()?;
    Ok(result)
}
fn selected_owner_for_get(
    tx: &Transaction<'_>,
    owner: &crate::AdmittedOwner<'_>,
    id: &str,
) -> Result<String, ConversationGetError> {
    let source:Option<String>=tx.query_row("SELECT source FROM main.conversations WHERE user_id=?1 AND id=COALESCE((SELECT canonical_id FROM main.phone_conversation_aliases WHERE user_id=?1 AND old_id=?2),?2)",params![owner.user_id(),id],|r|r.get(0)).optional()?;
    let _ = source;
    Ok(owner.user_id().to_owned())
}
pub(crate) fn apply_primary_stored_conversation_get(
    connection: &mut Connection,
    store: &ReadStore,
    bearer: &str,
    outer: &crate::private_stored_token::VerifiedStoredToken<'_>,
    inner: &crate::private_stored_token::VerifiedStoredToken<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, ConversationGetError> {
    let (id, ignored) = parse_conversation_get(args)?;
    apply_stored_conversation_detail(
        connection,
        store,
        bearer,
        outer,
        inner,
        id,
        ignored,
        crate::primary_write_transaction::PrimaryWriteOperation::ConversationGet,
        clock,
    )
}

/// Actual stored chat read uses the legacy channels.read tail, not a
/// substituted conversation.get grant. The owner expiry/readback is identical.
pub(crate) fn apply_primary_stored_channels_read_chat(
    connection: &mut Connection,
    store: &ReadStore,
    bearer: &str,
    outer: &crate::private_stored_token::VerifiedStoredToken<'_>,
    inner: &crate::private_stored_token::VerifiedStoredToken<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, ConversationGetError> {
    use crate::mcp_channels_read_plain::{
        parse_stored_chat_read, stored_adapter_source_matches, stored_read_media_delivery,
    };
    use crate::primary_write_transaction::PrimaryWriteOperation::ChannelsReadChat;
    let input = parse_stored_chat_read(args).map_err(|_| ConversationGetError::Invalid)?;
    // Legacy StoredChannelAdapter invokes conversation() (and owner expiry)
    // before checking its source and canonical ignored chat.
    let mut result = apply_stored_conversation_detail(
        connection,
        store,
        bearer,
        outer,
        inner,
        input.id,
        false,
        ChannelsReadChat,
        clock,
    )?;
    let chat = result
        .get_mut("conversation")
        .ok_or(ConversationGetError::Unavailable)?;
    if chat.is_null() {
        return Ok(json!({"ok":false,"error":"chat not found"}));
    }
    let source = chat["source"]
        .as_str()
        .ok_or(ConversationGetError::Unavailable)?;
    let canonical = chat["id"]
        .as_str()
        .ok_or(ConversationGetError::Unavailable)?;
    if !stored_adapter_source_matches(input.channel, source) || input.ignored.contains(&canonical) {
        return Ok(json!({"ok":false,"error":"chat not found"}));
    }
    let messages = chat["messages"]
        .as_array_mut()
        .ok_or(ConversationGetError::Unavailable)?;
    let mut delivery = Vec::new();
    for message in messages.iter_mut().rev() {
        let source = message["source"]
            .as_str()
            .ok_or(ConversationGetError::Unavailable)?;
        let message_id = message["message_id"]
            .as_str()
            .ok_or(ConversationGetError::Unavailable)?;
        if let Some(attachments) = message.get("attachments") {
            let metadata = attachments
                .as_array()
                .ok_or(ConversationGetError::Unavailable)?;
            delivery.extend(
                stored_read_media_delivery(source, message_id, metadata, input.include_images)
                    .map_err(|_| ConversationGetError::Unavailable)?,
            );
        }
        let body = message["body"]
            .as_str()
            .ok_or(ConversationGetError::Unavailable)?;
        message["body"] = json!(body.chars().take(65_536).collect::<String>());
    }
    Ok(json!({"ok":true,"chat":chat,"media_delivery":delivery}))
}

fn apply_stored_conversation_detail(
    connection: &mut Connection,
    store: &ReadStore,
    bearer: &str,
    outer: &crate::private_stored_token::VerifiedStoredToken<'_>,
    inner: &crate::private_stored_token::VerifiedStoredToken<'_>,
    id: &str,
    skip_expiry: bool,
    operation: crate::primary_write_transaction::PrimaryWriteOperation,
    mut clock: impl FnMut() -> f64,
) -> Result<Value, ConversationGetError> {
    use crate::primary_write_transaction::{
        check_stored_token, execute_stored_write, PrimaryWriteError,
    };
    let verify = |now| -> Result<String, ConversationGetError> {
        if outer.metadata() != inner.metadata()
            || !outer.matches_presented_bearer(bearer)
            || !inner.matches_presented_bearer(bearer)
        {
            return Err(PrimaryWriteError::StoredAdmission.into());
        }
        check_stored_token(&store.connection, outer, now, operation)?;
        check_stored_token(&store.connection, inner, now, operation)?;
        if !crate::primary_write_transaction::operation_capability_enabled(
            &store.connection,
            outer.metadata().owner_id(),
            operation,
        )? {
            return Err(PrimaryWriteError::ReadDisabled.into());
        }
        Ok(outer.metadata().owner_id().to_owned())
    };
    let expected = verify(clock())?;
    if skip_expiry {
        return Ok(empty_conversation());
    }
    let actual = execute_stored_write(
        connection,
        bearer,
        outer,
        inner,
        operation,
        &mut clock,
        |tx, owner, _| selected_owner_for_get(tx, owner, id),
    )?;
    if actual != expected || verify(clock())? != actual {
        return Err(ConversationGetError::Unavailable);
    }
    let owner =
        crate::AdmittedOwner::from_admission(&actual).ok_or(ConversationGetError::Unavailable)?;
    let result = ordinary_projection(store, &owner, id, operation)?;
    if verify(clock())? != actual {
        return Err(ConversationGetError::Unavailable);
    }
    Ok(result)
}
pub(crate) fn apply_primary_configured_conversation_get(
    connection: &mut Connection,
    policy: &crate::auth_startup_config::SelectedAuthStartup,
    authorization: &str,
    store: &ReadStore,
    outer: &crate::configured_owner_principal::VerifiedConfiguredOwner<'_>,
    inner: &crate::configured_owner_principal::VerifiedConfiguredOwner<'_>,
    args: &Value,
    mut clock: impl FnMut() -> f64,
) -> Result<Value, ConversationGetError> {
    use crate::primary_write_transaction::{
        execute_configured_write, PrimaryWriteError, PrimaryWriteOperation::ConversationGet,
    };
    let (id, ignored) = parse_conversation_get(args)?;
    let verify = || -> Result<String, ConversationGetError> {
        if !outer.matches_presented_authorization(authorization)
            || !inner.matches_presented_authorization(authorization)
        {
            return Err(PrimaryWriteError::ConfiguredAdmission.into());
        }
        let a = outer
            .current_identity(store)
            .map_err(|_| PrimaryWriteError::ConfiguredAdmission)?;
        let b = inner
            .current_identity(store)
            .map_err(|_| PrimaryWriteError::ConfiguredAdmission)?;
        if a != b {
            return Err(PrimaryWriteError::ConfiguredAdmission.into());
        }
        if !crate::primary_write_transaction::operation_capability_enabled(
            &store.connection,
            a.user_id(),
            ConversationGet,
        )? {
            return Err(PrimaryWriteError::ReadDisabled.into());
        }
        Ok(a.user_id().to_owned())
    };
    let expected = verify()?;
    if ignored {
        return Ok(empty_conversation());
    }
    let actual = execute_configured_write(
        connection,
        policy,
        authorization,
        store,
        outer,
        inner,
        ConversationGet,
        &mut clock,
        |tx, owner, _| selected_owner_for_get(tx, owner, id),
    )?;
    if actual != expected || verify()? != actual {
        return Err(ConversationGetError::Unavailable);
    }
    let owner =
        crate::AdmittedOwner::from_admission(&actual).ok_or(ConversationGetError::Unavailable)?;
    let result = ordinary_projection(store, &owner, id, ConversationGet)?;
    if verify()? != actual {
        return Err(ConversationGetError::Unavailable);
    }
    Ok(result)
}
#[path = "ordinary_history_draft_details.rs"]
mod draft_details;

#[path = "ordinary_history_effect_gate.rs"]
mod effect_gate;

#[cfg(test)]
#[path = "ordinary_history_completion_tests.rs"]
mod tests;
#[path = "diagnostic_chat_read.rs"] pub(crate) mod diagnostic_chat_read;
