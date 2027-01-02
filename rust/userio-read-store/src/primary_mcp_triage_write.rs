//! Actual primary MCP triage-setting admission in the selected read runtime.
//! Normalization, exact authentic principal and current legacy send refusal
//! precede the explicit missing-writer boundary. No AdmittedOwner for
//! mutation, writable SQLite handle, transaction or operation grant is made.
use super::{
    current_time, invalid_frame, principal::PrimaryPrincipalPair, tool_response, unavailable,
    NativeReadReply,
};
use crate::{
    primary_write_transaction::{operation_capability_enabled, PrimaryWriteOperation},
    ReadStore,
};
use rusqlite::Connection;
use serde_json::{json, Map, Number, Value};

pub(super) fn select_write(request: &Value) -> Option<PrimaryWriteOperation> {
    if request.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    match request.pointer("/params/name").and_then(Value::as_str)? {
        "userio.workspace.triage.set" => Some(PrimaryWriteOperation::TriageSet),
        "userio.workspace.triage.feedback" => Some(PrimaryWriteOperation::TriageFeedback),
        "userio.workspace.policy.set_default" => Some(PrimaryWriteOperation::PolicyDefaultSet),
        "userio.workspace.policy.telegram_bots.set" => Some(PrimaryWriteOperation::TelegramBotsSet),
        "userio.workspace.policy.chats.set" => Some(PrimaryWriteOperation::PolicyChatSet),
        "userio.workspace.exclusions.add" => Some(PrimaryWriteOperation::ExclusionAdd),
        "userio.workspace.exclusions.remove" => Some(PrimaryWriteOperation::ExclusionRemove),
        "userio.messages.prepare" => Some(PrimaryWriteOperation::MessagesPrepare),
        "userio.draft.status" => Some(PrimaryWriteOperation::DraftStatus),
        "userio.draft.reconcile_delivery" => Some(PrimaryWriteOperation::DraftReconcile),
        "userio.draft.update" => Some(PrimaryWriteOperation::DraftUpdate),
        "userio.draft.delete" => Some(PrimaryWriteOperation::DraftDelete),
        "userio.message.mark_seen" => Some(PrimaryWriteOperation::MarkSeen),
        "userio.workspace.claim" => Some(PrimaryWriteOperation::WorkspaceClaim),
        "userio.workspace.renew" => Some(PrimaryWriteOperation::WorkspaceRenew),
        "userio.workspace.complete" => Some(PrimaryWriteOperation::WorkspaceComplete),
        "userio.workspace.fail" => Some(PrimaryWriteOperation::WorkspaceFail),
        "userio.conversation.delete_local" => Some(PrimaryWriteOperation::DeleteLocalConversation),
        "userio.conversation.get" => Some(PrimaryWriteOperation::ConversationGet),
        "userio.messenger.history" => Some(PrimaryWriteOperation::MessengerStoredHistory),
        "userio.channels.read"
            if request
                .pointer("/params/arguments/chat_id")
                .is_some_and(|v| {
                    !v.is_null()
                        && v.as_str().is_none_or(|s| {
                            !s.trim_matches(|c: char| {
                                c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
                            })
                            .is_empty()
                        })
                }) =>
        {
            Some(PrimaryWriteOperation::ChannelsReadChat)
        }
        "userio.messages.send" => Some(PrimaryWriteOperation::MessagesApprovedReplay),
        _ => None,
    }
}

fn normalize_default(request: &Value) -> Result<Value, NativeReadReply> {
    let args = request
        .pointer("/params/arguments")
        .and_then(Value::as_object)
        .ok_or_else(invalid_frame)?;
    if args.len() != 2 {
        return Err(invalid_frame());
    }
    let kind = args
        .get("conversation_kind")
        .and_then(Value::as_str)
        .ok_or_else(invalid_frame)?;
    if !matches!(
        kind,
        "direct" | "group" | "channel" | "unknown" | "telegram_bot"
    ) {
        return Err(invalid_frame());
    }
    let enabled = match args.get("enabled").ok_or_else(invalid_frame)? {
        Value::Bool(v) => *v,
        Value::String(s) if s.eq_ignore_ascii_case("true") => true,
        Value::String(s) if s.eq_ignore_ascii_case("false") => false,
        _ => return Err(invalid_frame()),
    };
    Ok(json!({"conversation_kind":kind,"enabled":enabled}))
}

// The exact legacy schema has these three optional fields only. Null is
// retained: legacy argument normalization allows it and the setter treats
// it as omitted. Method/owner/capability cannot be supplied in arguments.
fn normalize_patch(request: &Value) -> Result<Value, NativeReadReply> {
    let empty = Map::new();
    let args = match request.pointer("/params/arguments") {
        None => &empty,
        Some(value) => value.as_object().ok_or_else(invalid_frame)?,
    };
    let mut patch = Map::new();
    for (field, value) in args {
        let converted = match field.as_str() {
            "enabled" if value.is_null() || value.is_boolean() => value.clone(),
            "enabled" => match value.as_str() {
                Some(s) if s.eq_ignore_ascii_case("true") => json!(true),
                Some(s) if s.eq_ignore_ascii_case("false") => json!(false),
                _ => return Err(invalid_frame()),
            },
            "threshold" | "min_confidence" if value.is_null() || value.is_number() => value.clone(),
            "threshold" | "min_confidence" => {
                let s = value.as_str().ok_or_else(invalid_frame)?;
                let n = s
                    .trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
                    .parse::<f64>()
                    .map_err(|_| invalid_frame())?;
                Value::Number(Number::from_f64(n).ok_or_else(invalid_frame)?)
            }
            // Legacy mutation descriptor rejects unknown fields outright.
            _ => return Err(invalid_frame()),
        };
        patch.insert(field.clone(), converted);
    }
    Ok(Value::Object(patch))
}

#[path = "primary_mcp_activated_effect.rs"]
mod activated_effect;
#[path = "primary_mcp_workspace_claim.rs"]
mod workspace_claim;

pub(super) fn serve_write(
    store: &ReadStore,
    pair: &PrimaryPrincipalPair<'_, '_>,
    request: &Value,
    operation: PrimaryWriteOperation,
    authorization: &str,
    compact: bool,
    policy: &crate::auth_startup_config::SelectedAuthStartup,
    writer: Option<&mut Connection>,
) -> Result<NativeReadReply, NativeReadReply> {
    if select_write(request) != Some(operation) {
        return Err(invalid_frame());
    }
    let mut ignored_fields = Vec::new();
    if matches!(operation,PrimaryWriteOperation::ChannelsReadChat|PrimaryWriteOperation::MessengerStoredHistory) && pair.is_configured() {
        return Err(super::forbidden());
    }
    if operation==PrimaryWriteOperation::MessengerStoredHistory && !policy.proves_empty_messenger_registry(){
        return Err(unavailable());
    }
    let (normalized_patch, searched_fields) = match operation {
        PrimaryWriteOperation::TriageSet => (
            normalize_patch(request)?,
            "enabled, threshold, min_confidence",
        ),
        PrimaryWriteOperation::TriageFeedback => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            crate::workspace_triage_base_schema::settings_read::feedback::store::complete::parse_feedback(args).map_err(|_|invalid_frame())?;
            (args.clone(), "event_seq, request_id, label")
        }
        PrimaryWriteOperation::TelegramBotsSet => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            crate::workspace_chat_policy_reader::defaults::proposal::effect::normalize_telegram_bots(args).map_err(|_|invalid_frame())?;
            (args.clone(), "enabled")
        }
        PrimaryWriteOperation::PolicyDefaultSet => {
            (normalize_default(request)?, "conversation_kind, enabled")
        }
        PrimaryWriteOperation::PolicyChatSet => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            crate::workspace_chat_policy_reader::mcp_evaluate::proposal::effect::parse_chat_setting(args).map_err(|_| invalid_frame())?;
            (args.clone(), "conversation_id, action, reason")
        }
        PrimaryWriteOperation::ExclusionAdd | PrimaryWriteOperation::ExclusionRemove => {
            use crate::workspace_chat_policy_reader::exclusions::proposal::{
                effect::parse_exclusion, Operation,
            };
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            let add = operation == PrimaryWriteOperation::ExclusionAdd;
            parse_exclusion(
                args,
                if add {
                    Operation::Add
                } else {
                    Operation::Remove
                },
            )
            .map_err(|_| invalid_frame())?;
            (
                args.clone(),
                if add {
                    "conversation_id, reason"
                } else {
                    "conversation_id"
                },
            )
        }
        PrimaryWriteOperation::MessagesPrepare => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            crate::draft_prepare_store::parse_text_prepare(args).map_err(
                |error| match error {
                    crate::draft_prepare_store::PrepareTextError::Unsupported => unavailable(),
                    _ => invalid_frame(),
                },
            )?;
            (
                args.clone(),
                "conversation_id, account_ref, identifier, text, request_id",
            )
        }
        PrimaryWriteOperation::DraftReconcile => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            crate::primary_approved_replay::normalize_reconcile_args(args).map_err(|error| {
                match error {
                    crate::draft_prepare_store::PrepareTextError::Unsupported => unavailable(),
                    _ => invalid_frame(),
                }
            })?;
            (
                args.clone(),
                "draft_id, confirm, expected_text, expected_chat_id, expected_attachments",
            )
        }
        PrimaryWriteOperation::DraftStatus => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            crate::primary_draft_status::parse_status_query(args).map_err(|_| invalid_frame())?;
            (args.clone(), "conversation_id, draft_id, request_id")
        }
        PrimaryWriteOperation::DraftUpdate => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            crate::primary_draft_mutation::parse_update(args).map_err(|_| invalid_frame())?;
            (args.clone(), "draft_id, body")
        }
        PrimaryWriteOperation::DraftDelete => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            crate::primary_draft_mutation::parse_delete(args).map_err(|_| invalid_frame())?;
            (args.clone(), "draft_id")
        }
        PrimaryWriteOperation::MessengerStoredHistory => {
            use crate::mcp_stored_messenger_history::{parse_stored_messenger_history,StoredMessengerHistoryError};
            let (args,ignored)=userio_core::primary_mcp_arguments::normalize_tool_call(
                request,userio_core::StoredRestrictionScope::PersonalFull
            ).map_err(|_|invalid_frame())?;
            ignored_fields=ignored;
            match parse_stored_messenger_history(&args){
                Ok(_)=>(),
                Err(StoredMessengerHistoryError::Refused(reason))=>return tool_response(
                    request,operation.tool(),"account_ref, conversation_id, limit, cursor, refresh",json!({"ok":false,"error":reason}),&ignored_fields,compact),
                Err(_)=>return Err(unavailable()),
            }
            (args,"account_ref, conversation_id, limit, cursor, refresh")
        }
        PrimaryWriteOperation::ChannelsReadChat => {
            use crate::mcp_channels_read_plain::{parse_stored_chat_read, PlainReadError};
            let (args, ignored) = userio_core::primary_mcp_arguments::normalize_tool_call(
                request,
                userio_core::StoredRestrictionScope::PersonalFull,
            )
            .map_err(|_| invalid_frame())?;
            ignored_fields = ignored;
            match parse_stored_chat_read(&args) {
                Ok(_)=>(),
                Err(PlainReadError::Invalid(reason))=>return tool_response(
                    request,operation.tool(),"channel, chat_id, message_id, before_id, history_limit, ignored_chats, include_images",
                    json!({"ok":false,"error":reason}),&ignored_fields,compact),
                Err(PlainReadError::Unsupported)|Err(PlainReadError::Unavailable)=>return Err(unavailable()),
            }
            (args,"channel, chat_id, message_id, before_id, history_limit, ignored_chats, include_images")
        }
        PrimaryWriteOperation::ConversationGet => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            crate::ordinary_stored_history::enrichment::completion::parse_conversation_get(args)
                .map_err(|_| invalid_frame())?;
            (args.clone(), "conversation_id, ignored_chats")
        }
        PrimaryWriteOperation::DeleteLocalConversation => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            crate::conversation_delete_local::validate_delete_local(args)
                .map_err(|_| invalid_frame())?;
            (args.clone(), "conversation_id, confirm")
        }
        PrimaryWriteOperation::MarkSeen => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            crate::local_mark_seen_candidate::store::parse_mark_seen(args)
                .map_err(|_| invalid_frame())?;
            (args.clone(), "source, message_id")
        }
        PrimaryWriteOperation::WorkspaceClaim => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            workspace_claim::parse_claim(args).map_err(|_| invalid_frame())?;
            (
                args.clone(),
                "worker_id, lease_seconds, after, telegram_direct_only",
            )
        }
        PrimaryWriteOperation::WorkspaceRenew | PrimaryWriteOperation::WorkspaceComplete | PrimaryWriteOperation::WorkspaceFail => {
            let args=request.pointer("/params/arguments").ok_or_else(invalid_frame)?;
            workspace_claim::parse_transition(operation,args).map_err(|_|invalid_frame())?;
            (args.clone(),"event_seq, worker_id")
        }
        PrimaryWriteOperation::MessagesApprovedReplay => {
            let args = request
                .pointer("/params/arguments")
                .ok_or_else(invalid_frame)?;
            crate::primary_approved_replay::parse_approved_replay(args).map_err(
                |error| match error {
                    crate::draft_prepare_store::PrepareTextError::Unsupported => unavailable(),
                    _ => invalid_frame(),
                },
            )?;
            (
                args.clone(),
                "draft_id, confirm, expected_text, expected_chat_id, expected_attachments",
            )
        }
    };
    // The existing pair was observed twice from the exact retained TCP
    // head. Bind the real framed bearer to both read receipts here, never
    // convert configured service identity into a stored-token write grant.
    // Once an independently activated writer exists, these same receipts,
    // bearer and normalized patch are the operation effect inputs.
    match pair {
        PrimaryPrincipalPair::Stored(outer, inner) => {
            let bearer = crate::bearer_header_text::stored_bearer_text(authorization)
                .ok_or_else(unavailable)?;
            if outer.metadata() != inner.metadata()
                || !outer.matches_presented_bearer(bearer)
                || !inner.matches_presented_bearer(bearer)
            {
                return Err(unavailable());
            }
        }
        PrimaryPrincipalPair::Configured(outer, inner) => {
            if !outer.matches_presented_authorization(authorization)
                || !inner.matches_presented_authorization(authorization)
            {
                return Err(unavailable());
            }
        }
    }
    if !store
        .connection
        .is_readonly("main")
        .map_err(|_| unavailable())?
    {
        return Err(unavailable());
    }
    let snapshot = store
        .connection
        .unchecked_transaction()
        .map_err(|_| unavailable())?;
    let observed = (|| {
        let owner = pair.current_write_owner(store, current_time()?, operation)?;
        let send = operation_capability_enabled(&snapshot, &owner, operation)
            .map_err(|_| unavailable())?;
        if pair.current_write_owner(store, current_time()?, operation)? != owner {
            return Err(unavailable());
        }
        Ok((owner, send))
    })();
    snapshot.rollback().map_err(|_| unavailable())?;
    let (owner, send) = observed?;
    if pair.current_write_owner(store, current_time()?, operation)? != owner
        || operation_capability_enabled(&store.connection, &owner, operation)
            .map_err(|_| unavailable())?
            != send
        || pair.current_write_owner(store, current_time()?, operation)? != owner
    {
        return Err(unavailable());
    }
    if !send {
        return tool_response(
            request,
            operation.tool(),
            searched_fields,
            json!({"ok":false,"error":if operation.requires_send() {"send_capability_disabled"} else {"read_capability_disabled"}}),
            &ignored_fields,
            compact,
        );
    }
    // A positive read-side send observation is never writer authority.
    // The activated staged caller supplies the real same-store retained
    // connection; the ordinary configured runtime passes None.
    if operation == PrimaryWriteOperation::DeleteLocalConversation
        && normalized_patch.get("confirm").and_then(Value::as_bool) != Some(true)
    {
        return tool_response(
            request,
            operation.tool(),
            searched_fields,
            json!({"ok":false,"error":"exact_confirmation_required"}),
            &ignored_fields,
            compact,
        );
    }
    if operation == PrimaryWriteOperation::ConversationGet
        && crate::ordinary_stored_history::enrichment::completion::parse_conversation_get(
            &normalized_patch,
        )
        .map_err(|_| invalid_frame())?
        .1
    {
        return tool_response(
            request,
            operation.tool(),
            searched_fields,
            json!({"ok":true,"conversation":null}),
            &ignored_fields,
            compact,
        );
    }
    let Some(writer) = writer else {
        return Ok(NativeReadReply {
            status: 503,
            body: json!({"error":"primary MCP writer unavailable"}),
        });
    };
    let body = match activated_effect::execute(
        writer,
        store,
        policy,
        pair,
        authorization,
        operation,
        &normalized_patch,
    ) {
        Ok(body) => body,
        Err(activated_effect::WriteRefusal::Disabled) => {
            json!({"ok":false,"error":"send_capability_disabled"})
        }
        Err(activated_effect::WriteRefusal::ReadDisabled) => {
            json!({"ok":false,"error":"read_capability_disabled"})
        }
        Err(activated_effect::WriteRefusal::DeliveryInProgress) => {
            json!({"ok":false,"error":"conversation has a delivery in progress","next_step":"Fix the reported argument and call the same tool again.","retry_allowed":true})
        }
        Err(activated_effect::WriteRefusal::Unavailable) => return Err(unavailable()),
    };
    tool_response(
        request,
        operation.tool(),
        searched_fields,
        body,
        &ignored_fields,
        compact,
    )
}
