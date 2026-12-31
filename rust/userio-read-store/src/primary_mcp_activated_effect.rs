//! Actual finite selected-stage dispatcher. The parent only supplies its
//! already-owned activated writer, actual framed bearer and matched read pair.
use super::{current_time, PrimaryPrincipalPair, PrimaryWriteOperation};
use crate::{
    auth_startup_config::SelectedAuthStartup,
    conversation_delete_local::{
        apply_primary_configured_delete_local, apply_primary_stored_delete_local, DeleteLocalError,
    },
    draft_prepare_store::{
        apply_primary_configured_prepare_request, apply_primary_stored_prepare_request,
        PrepareTextError,
    },
    local_mark_seen_candidate::store::{
        apply_primary_configured_mark_seen, apply_primary_stored_mark_seen, PrimaryMarkSeenError,
    },
    ordinary_stored_history::enrichment::completion::{
        apply_primary_configured_conversation_get, apply_primary_stored_channels_read_chat,
        apply_primary_stored_conversation_get, ConversationGetError,
    },
    primary_approved_replay::{
        apply_primary_configured_approved_replay, apply_primary_stored_approved_replay,
    },
    primary_draft_mutation::{
        apply_primary_configured_draft_delete, apply_primary_configured_draft_update,
        apply_primary_stored_draft_delete, apply_primary_stored_draft_update, DraftMutationError,
    },
    primary_draft_status::{
        apply_primary_configured_status_request, apply_primary_stored_status_request,
    },
    primary_write_transaction::{
        apply_primary_configured_feedback, apply_primary_stored_feedback, PrimaryWriteError,
    },
    workspace_chat_policy_reader::defaults::proposal::effect::{
        apply_primary_configured_default_request, apply_primary_configured_telegram_bots_request,
        apply_primary_stored_default_request, apply_primary_stored_telegram_bots_request,
        DefaultEffectError,
    },
    workspace_chat_policy_reader::exclusions::proposal::effect::{
        apply_primary_configured_exclusion_add, apply_primary_configured_exclusion_remove,
        apply_primary_stored_exclusion_add, apply_primary_stored_exclusion_remove,
        ExclusionEffectError,
    },
    workspace_chat_policy_reader::mcp_evaluate::proposal::effect::{
        apply_primary_configured_chat_setting, apply_primary_stored_chat_setting, ChatEffectError,
    },
    workspace_triage_base_schema::settings_read::feedback::store::complete::CompleteFeedbackError,
    workspace_triage_base_schema::settings_read::proposal::effect::{
        apply_primary_configured_triage_request, apply_primary_stored_triage_request,
        TriageEffectError,
    },
    ReadStore,
};
use rusqlite::Connection;
use serde_json::{json, Value};

pub(super) enum WriteRefusal {
    Disabled,
    ReadDisabled,
    DeliveryInProgress,
    Unavailable,
}
use WriteRefusal::*;
fn triage_error(error: TriageEffectError) -> WriteRefusal {
    match error {
        TriageEffectError::SendDisabled => Disabled,
        _ => Unavailable,
    }
}
fn default_error(error: DefaultEffectError) -> WriteRefusal {
    match error {
        DefaultEffectError::SendDisabled => Disabled,
        _ => Unavailable,
    }
}
fn chat_error(error: ChatEffectError) -> WriteRefusal {
    match error {
        ChatEffectError::Admission(PrimaryWriteError::SendDisabled)
        | ChatEffectError::SendDisabled => Disabled,
        _ => Unavailable,
    }
}
fn exclusion_error(error: ExclusionEffectError) -> WriteRefusal {
    match error {
        ExclusionEffectError::Admission(PrimaryWriteError::SendDisabled)
        | ExclusionEffectError::SendDisabled => Disabled,
        _ => Unavailable,
    }
}
fn feedback_error(error: CompleteFeedbackError) -> WriteRefusal {
    match error {
        CompleteFeedbackError::Admission(PrimaryWriteError::SendDisabled) => Disabled,
        _ => Unavailable,
    }
}
fn draft_error(error: PrepareTextError) -> WriteRefusal {
    match error {
        PrepareTextError::Admission(PrimaryWriteError::SendDisabled) => Disabled,
        _ => Unavailable,
    }
}

fn conversation_get_error(error: ConversationGetError) -> WriteRefusal {
    match error {
        ConversationGetError::Admission(PrimaryWriteError::ReadDisabled) => ReadDisabled,
        _ => Unavailable,
    }
}
fn delete_local_error(error: DeleteLocalError) -> WriteRefusal {
    match error {
        DeleteLocalError::Admission(PrimaryWriteError::ReadDisabled) => ReadDisabled,
        DeleteLocalError::DeliveryInProgress => DeliveryInProgress,
        _ => Unavailable,
    }
}
fn mark_seen_error(error: PrimaryMarkSeenError) -> WriteRefusal {
    match error {
        PrimaryMarkSeenError::Admission(PrimaryWriteError::ReadDisabled) => ReadDisabled,
        _ => Unavailable,
    }
}

fn draft_mutation_error(error: DraftMutationError) -> WriteRefusal {
    match error {
        DraftMutationError::Admission(PrimaryWriteError::SendDisabled) => Disabled,
        _ => Unavailable,
    }
}

pub(super) fn execute(
    writer: &mut Connection,
    store: &ReadStore,
    policy: &SelectedAuthStartup,
    pair: &PrimaryPrincipalPair<'_, '_>,
    authorization: &str,
    operation: PrimaryWriteOperation,
    args: &Value,
) -> Result<Value, WriteRefusal> {
    let clock = || current_time().unwrap_or(f64::NAN);
    macro_rules! invoke {
        ($stored:path, $configured:path, $error:path) => {
            match pair {
                PrimaryPrincipalPair::Stored(outer, inner) => {
                    let bearer = crate::bearer_header_text::stored_bearer_text(authorization)
                        .ok_or(Unavailable)?;
                    $stored(writer, bearer, outer, inner, args, clock).map_err($error)
                }
                PrimaryPrincipalPair::Configured(outer, inner) => $configured(
                    writer,
                    policy,
                    authorization,
                    store,
                    outer,
                    inner,
                    args,
                    clock,
                )
                .map_err($error),
            }
        };
    }
    match operation {
        PrimaryWriteOperation::TriageSet => invoke!(
            apply_primary_stored_triage_request,
            apply_primary_configured_triage_request,
            triage_error
        ),
        PrimaryWriteOperation::TriageFeedback => invoke!(
            apply_primary_stored_feedback,
            apply_primary_configured_feedback,
            feedback_error
        ),
        PrimaryWriteOperation::TelegramBotsSet => invoke!(
            apply_primary_stored_telegram_bots_request,
            apply_primary_configured_telegram_bots_request,
            default_error
        ),
        PrimaryWriteOperation::PolicyDefaultSet => invoke!(
            apply_primary_stored_default_request,
            apply_primary_configured_default_request,
            default_error
        ),
        PrimaryWriteOperation::PolicyChatSet => invoke!(
            apply_primary_stored_chat_setting,
            apply_primary_configured_chat_setting,
            chat_error
        ),
        PrimaryWriteOperation::ExclusionAdd => invoke!(
            apply_primary_stored_exclusion_add,
            apply_primary_configured_exclusion_add,
            exclusion_error
        ),
        PrimaryWriteOperation::ExclusionRemove => invoke!(
            apply_primary_stored_exclusion_remove,
            apply_primary_configured_exclusion_remove,
            exclusion_error
        ),
        PrimaryWriteOperation::MessagesPrepare => invoke!(
            apply_primary_stored_prepare_request,
            apply_primary_configured_prepare_request,
            draft_error
        ),
        PrimaryWriteOperation::DraftStatus => invoke!(
            apply_primary_stored_status_request,
            apply_primary_configured_status_request,
            draft_error
        ),
        PrimaryWriteOperation::DraftUpdate => invoke!(
            apply_primary_stored_draft_update,
            apply_primary_configured_draft_update,
            draft_mutation_error
        ),
        PrimaryWriteOperation::DraftDelete => invoke!(
            apply_primary_stored_draft_delete,
            apply_primary_configured_draft_delete,
            draft_mutation_error
        ),
        PrimaryWriteOperation::MessengerStoredHistory => match pair {
            PrimaryPrincipalPair::Stored(outer,inner)=>{
                use crate::mcp_stored_messenger_history::{apply_primary_stored_messenger_history,StoredMessengerHistoryError};
                let bearer=crate::bearer_header_text::stored_bearer_text(authorization).ok_or(Unavailable)?;
                match apply_primary_stored_messenger_history(writer,policy,bearer,outer,inner,args,clock) {
                    Ok(body)=>Ok(body),
                    Err(StoredMessengerHistoryError::Refused(reason))=>Ok(json!({"ok":false,"error":reason})),
                    Err(StoredMessengerHistoryError::Admission(PrimaryWriteError::ReadDisabled))=>Err(ReadDisabled),
                    Err(_)=>Err(Unavailable),
                }
            }
            PrimaryPrincipalPair::Configured(..)=>Err(Unavailable),
        },
        PrimaryWriteOperation::ChannelsReadChat => match pair {
            PrimaryPrincipalPair::Stored(outer, inner) => {
                let bearer = crate::bearer_header_text::stored_bearer_text(authorization)
                    .ok_or(Unavailable)?;
                apply_primary_stored_channels_read_chat(
                    writer, store, bearer, outer, inner, args, clock,
                )
                .map_err(conversation_get_error)
            }
            PrimaryPrincipalPair::Configured(..) => Err(Unavailable),
        },
        PrimaryWriteOperation::ConversationGet => match pair {
            PrimaryPrincipalPair::Stored(outer, inner) => {
                let bearer = crate::bearer_header_text::stored_bearer_text(authorization)
                    .ok_or(Unavailable)?;
                apply_primary_stored_conversation_get(
                    writer, store, bearer, outer, inner, args, clock,
                )
                .map_err(conversation_get_error)
            }
            PrimaryPrincipalPair::Configured(outer, inner) => {
                apply_primary_configured_conversation_get(
                    writer,
                    policy,
                    authorization,
                    store,
                    outer,
                    inner,
                    args,
                    clock,
                )
                .map_err(conversation_get_error)
            }
        },
        PrimaryWriteOperation::DeleteLocalConversation => invoke!(
            apply_primary_stored_delete_local,
            apply_primary_configured_delete_local,
            delete_local_error
        ),
        PrimaryWriteOperation::MarkSeen => invoke!(
            apply_primary_stored_mark_seen,
            apply_primary_configured_mark_seen,
            mark_seen_error
        ),
        PrimaryWriteOperation::WorkspaceClaim => super::workspace_claim::execute(
            writer,store,policy,pair,authorization,args,clock
        ),
        PrimaryWriteOperation::DraftReconcile => {
            // Select the actual owner-scoped stored conversation source once.
            // Each concrete writer then re-observes exact owner/payload/route/
            // pin under admission; no provider fallback after any GET.
            let normalized = crate::primary_approved_replay::normalize_reconcile_args(args)
                .map_err(draft_error)?;
            let request = crate::primary_approved_replay::parse_approved_replay(&normalized)
                .map_err(draft_error)?;
            let owner_id = pair
                .current_write_owner(store, current_time().map_err(|_| Unavailable)?, operation)
                .map_err(|_| Unavailable)?;
            let owner = crate::AdmittedOwner::from_admission(&owner_id).ok_or(Unavailable)?;
            let source = crate::conversation_identity::lookup_conversation_identity(
                &store.connection,
                &owner,
                request.chat,
            )
            .map_err(|_| Unavailable)?
            .ok_or(Unavailable)?
            .source;
            #[cfg(feature = "whatsapp-native-draft-send")]
            if source == "whatsapp" && policy.selected_whatsapp_bridge().is_some() {
                return match pair {
                    PrimaryPrincipalPair::Stored(outer, inner) => {
                        let bearer = crate::bearer_header_text::stored_bearer_text(authorization)
                            .ok_or(Unavailable)?;
                        crate::primary_whatsapp_send::apply_primary_stored_whatsapp_reconcile(
                            writer, policy, bearer, outer, inner, args, clock,
                        )
                        .map_err(draft_error)
                    }
                    PrimaryPrincipalPair::Configured(outer, inner) => {
                        crate::primary_whatsapp_send::apply_primary_configured_whatsapp_reconcile(
                            writer,
                            policy,
                            authorization,
                            store,
                            outer,
                            inner,
                            args,
                            clock,
                        )
                        .map_err(draft_error)
                    }
                };
            }
            #[cfg(feature = "sms-native-draft-send")]
            if source == "sms" && policy.selected_sms_gateway().is_some() {
                return match pair {
                    PrimaryPrincipalPair::Stored(outer, inner) => {
                        let bearer = crate::bearer_header_text::stored_bearer_text(authorization)
                            .ok_or(Unavailable)?;
                        crate::primary_sms_send::apply_primary_stored_sms_reconcile(
                            writer, policy, bearer, outer, inner, args, clock,
                        )
                        .map_err(draft_error)
                    }
                    PrimaryPrincipalPair::Configured(outer, inner) => {
                        crate::primary_sms_send::apply_primary_configured_sms_reconcile(
                            writer,
                            policy,
                            authorization,
                            store,
                            outer,
                            inner,
                            args,
                            clock,
                        )
                        .map_err(draft_error)
                    }
                };
            }
            let _ = source;
            Err(Unavailable)
        }
        PrimaryWriteOperation::WorkspaceRenew | PrimaryWriteOperation::WorkspaceComplete | PrimaryWriteOperation::WorkspaceFail => super::workspace_claim::execute_transition(
            writer,store,policy,pair,authorization,operation,args,clock
        ),
        PrimaryWriteOperation::MessagesApprovedReplay => {
            let existing = invoke!(
                apply_primary_stored_approved_replay,
                apply_primary_configured_approved_replay,
                draft_error
            );
            // A failed *read-only historical replay* may enter one
            // separately selected registered provider. No fallback is
            // permitted after any send/unknown result.
            match existing {
                Ok(value) => return Ok(value),
                Err(Disabled) => return Err(Disabled),
                Err(Unavailable) => {}
                Err(ReadDisabled) => return Err(ReadDisabled),
                Err(DeliveryInProgress) => return Err(DeliveryInProgress),
            }
            #[cfg(feature = "whatsapp-native-draft-send")]
            if policy.selected_whatsapp_bridge().is_some() {
                return match pair {
                    PrimaryPrincipalPair::Stored(outer, inner) => {
                        let bearer = crate::bearer_header_text::stored_bearer_text(authorization)
                            .ok_or(Unavailable)?;
                        crate::primary_whatsapp_send::apply_primary_stored_whatsapp_send(
                            writer, policy, bearer, outer, inner, args, clock,
                        )
                        .map_err(draft_error)
                    }
                    PrimaryPrincipalPair::Configured(outer, inner) => {
                        crate::primary_whatsapp_send::apply_primary_configured_whatsapp_send(
                            writer,
                            policy,
                            authorization,
                            store,
                            outer,
                            inner,
                            args,
                            clock,
                        )
                        .map_err(draft_error)
                    }
                };
            }
            #[cfg(feature = "sms-native-draft-send")]
            if policy.selected_sms_gateway().is_some() {
                return match pair {
                    PrimaryPrincipalPair::Stored(outer, inner) => {
                        let bearer = crate::bearer_header_text::stored_bearer_text(authorization)
                            .ok_or(Unavailable)?;
                        crate::primary_sms_send::apply_primary_stored_sms_send(
                            writer, policy, bearer, outer, inner, args, clock,
                        )
                        .map_err(draft_error)
                    }
                    PrimaryPrincipalPair::Configured(outer, inner) => {
                        crate::primary_sms_send::apply_primary_configured_sms_send(
                            writer,
                            policy,
                            authorization,
                            store,
                            outer,
                            inner,
                            args,
                            clock,
                        )
                        .map_err(draft_error)
                    }
                };
            }
            Err(Unavailable)
        }
    }
}
