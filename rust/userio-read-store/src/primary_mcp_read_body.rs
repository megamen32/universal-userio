//! Execute the admitted primary MCP read over the existing retained snapshot.
//! No request can select its owner or open another store.
use super::principal::PrimaryPrincipalPair;
use super::{current_time, forbidden, read_gate, unavailable, NativeReadReply, PrimaryReadTool};
use crate::{
    auth_startup_config::SelectedAuthStartup,
    mcp_channels_list::McpListError,
    mcp_channels_read_plain::PlainReadError,
    mcp_inbox_list::InboxError,
    workspace_chat_policy::ReadCapabilityFact,
    workspace_chat_policy_reader::{
        chat_list::{ChatListError, ChatListFilters},
        claim_log::ClaimLogReadError,
    },
    workspace_claims_base_schema::validate_workspace_claims_read_snapshot,
    AdmittedOwner, ReadStore,
};
use serde_json::{json, Value};

pub(super) fn read_primary_body(
    store: &ReadStore,
    policy: &SelectedAuthStartup,
    pair: &PrimaryPrincipalPair<'_, '_>,
    tool: PrimaryReadTool,
    arguments: &Value,
) -> Result<Value, NativeReadReply> {
    // Existing retained actual readonly connection only, never a new store
    // opened using request inputs.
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
    let result: Result<(Value, bool, String), NativeReadReply> = (|| {
        let owner_id = pair.current_owner(store, current_time()?, Some(tool))?;
        let owner = AdmittedOwner::from_admission(&owner_id).ok_or_else(unavailable)?;
        let read = read_gate(&snapshot, owner.user_id())?;
        // The existing profile-sharing dispatch checks the full profile
        // before the general read-capability branch and exposes only its
        // grant metadata. All other reads retain the existing preference gate.
        let body = if read || matches!(tool, PrimaryReadTool::ProfileShareList | PrimaryReadTool::ProfileShareAudit) {
            match tool {
                PrimaryReadTool::ProfileShareList => store
                    .owner_primary_profile_shares_in_snapshot(&owner, &snapshot)
                    .map_err(|_| unavailable())?,
                PrimaryReadTool::ProfileShareAudit => {
                    let share_id = arguments.get("share_id").and_then(Value::as_str);
                    store.owner_primary_profile_audit_in_snapshot(&owner, &snapshot, share_id)
                        .map_err(|_| unavailable())?
                },
                PrimaryReadTool::DiagnosticRead => {
                    let id = arguments.get("conversation_id").and_then(Value::as_str).unwrap_or("");
                    crate::ordinary_stored_history::enrichment::completion::diagnostic_chat_read::
                        diagnostic_read_in_snapshot(store, &snapshot, &owner, id, current_time()?)
                        .map_err(|_| unavailable())?
                        .unwrap_or_else(|| json!({"ok":false,"error":"diagnostic_chat_not_found",
                            "next_step":"Fix the reported argument and call the same tool again.",
                            "retry_allowed":true}))
                },
                PrimaryReadTool::StoredSmsEvents => {
                    // This is the existing full-personal, dual-observed
                    // read-only snapshot; configured service remains absent
                    // from the exact per-tool admission allowlist.
                    use crate::mcp_stored_messenger_history::{
                        project_admitted_sms_account_events, StoredMessengerHistoryError,
                    };
                    let account = arguments
                        .get("account_ref")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty());
                    let after = match arguments.get("after") {
                        None | Some(Value::Null) => Some(None),
                        Some(value) => value.as_i64().filter(|v| *v >= 0).map(Some),
                    };
                    let limit = match arguments.get("limit") {
                        None => Some(50),
                        Some(value) => value
                            .as_u64()
                            .filter(|v| (1..=100).contains(v))
                            .map(|v| v as usize),
                    };
                    match (account, after, limit) {
                        (Some(account), Some(after), Some(limit)) => {
                            match project_admitted_sms_account_events(
                                &snapshot, policy, &owner, account, after, limit,
                            ) {
                                Ok(mut body) => {
                                    body["ok"] = json!(true);
                                    body
                                }
                                Err(StoredMessengerHistoryError::Refused(reason)) => {
                                    json!({"ok":false,"error":reason})
                                }
                                Err(_) => return Err(unavailable()),
                            }
                        }
                        (None, _, _) => json!({"ok":false,"error":"account_not_found"}),
                        (_, None, _) => json!({"ok":false,"error":"invalid_event_cursor"}),
                        (_, _, None) => json!({"ok":false,"error":"limit_must_be_1_to_100"}),
                    }
                }
                PrimaryReadTool::Triage => {
                    let settings = store
                        .owner_workspace_triage_settings_in_snapshot(
                            &owner,
                            ReadCapabilityFact::Enabled,
                            &snapshot,
                        )
                        .map_err(|_| unavailable())?;
                    json!({"ok":true,"settings":settings})
                }
                PrimaryReadTool::UnreadResource => store
                    .owner_primary_mcp_unread_resource_in_snapshot(
                        &owner,
                        ReadCapabilityFact::Enabled,
                        &snapshot,
                    )
                    .map_err(|_| unavailable())?,
                PrimaryReadTool::RecentConversationsResource => {
                    // Legacy read_resource returns Store.conversations(limit=100)
                    // directly, without channel list compaction, provider effects,
                    // request filters or richer HTTP route enrichment.
                    if !snapshot
                        .query_row("PRAGMA query_only", [], |row| row.get::<_, bool>(0))
                        .map_err(|_| unavailable())?
                        || !store
                            .inspect_core_read_schema()
                            .map_err(|_| unavailable())?
                            .issues()
                            .is_empty()
                    {
                        return Err(unavailable());
                    }
                    let rows = store
                        .conversations(&owner, None, false, 100, None, None)
                        .map_err(|_| unavailable())?;
                    let mut conversations = Vec::with_capacity(rows.len());
                    for row in rows {
                        if !row.updated_at.is_finite()
                            || row.last_at.is_some_and(|v| !v.is_finite())
                            || row.unread_observed_at.is_some_and(|v| !v.is_finite())
                            || row.account_last_at.is_some_and(|v| !v.is_finite())
                        {
                            return Err(unavailable());
                        }
                        conversations.push(json!({
                            "id":row.id,"source":row.source,"sender":row.sender,
                            "identity_id":row.identity_id,"updated_at":row.updated_at,
                            "account_ref":row.account_ref,"peer_id":row.peer_id,
                            "preview":row.preview,"last_at":row.last_at,"unread_count":row.unread_count,
                            "unread_source":row.unread_source,"unread_observed_at":row.unread_observed_at,
                            "display_name":row.display_name,"account_last_at":row.account_last_at,
                        }));
                    }
                    json!({"conversations":conversations})
                }
                PrimaryReadTool::WorkspacePoll => {
                    let bound = |name, default| match arguments.get(name) {
                        None => Some(default),
                        Some(value) => value.as_i64(),
                    };
                    let after = bound("after", 0).filter(|v| *v >= 0);
                    let limit = bound("limit", 50).filter(|v| (1..=100).contains(v));
                    match (after, limit) {
                        (None, _) => {
                            json!({"ok":false,"error":"workspace cursor must be a non-negative integer"})
                        }
                        (_, None) => {
                            json!({"ok":false,"error":"workspace limit must be between 1 and 100"})
                        }
                        (Some(after), Some(limit)) => {
                            if !store
                                .inspect_core_read_schema()
                                .map_err(|_| unavailable())?
                                .issues()
                                .is_empty()
                            {
                                return Err(unavailable());
                            }
                            ReadStore::workspace_events_mcp_in_snapshot(
                                &owner,
                                ReadCapabilityFact::Enabled,
                                after,
                                limit,
                                &snapshot,
                            )
                            .map_err(|_| unavailable())?
                        }
                    }
                }
                PrimaryReadTool::StoredInbox => {
                    match store.owner_primary_mcp_inbox_in_snapshot(
                        &owner,
                        ReadCapabilityFact::Enabled,
                        arguments,
                        &snapshot,
                    ) {
                        Ok(body) => body,
                        Err(InboxError::Invalid(reason) | InboxError::Refused(reason)) => {
                            json!({"ok":false,"error":reason})
                        }
                        Err(InboxError::Unsupported) => return Err(forbidden()),
                        Err(InboxError::Unavailable) => return Err(unavailable()),
                    }
                }
                PrimaryReadTool::WorkspacePolicyChatsList => {
                    // Values have already been normalized by the exact
                    // descriptor. A nullable string filter is falsy in the
                    // legacy store; missing integer fields alone default.
                    let string = |key| arguments.get(key).and_then(Value::as_str).unwrap_or("");
                    let number = |key, default| match arguments.get(key) {
                        None => default,
                        Some(value) => value.as_i64().unwrap_or(-1),
                    };
                    let filters = ChatListFilters {
                        source: string("source"),
                        account_ref: string("account_ref"),
                        peer_id: string("peer_id"),
                        conversation_kind: string("conversation_kind"),
                        action: string("action"),
                        query: string("query"),
                        limit: number("limit", 100),
                        offset: number("offset", 0),
                    };
                    if !store
                        .inspect_core_read_schema()
                        .map_err(|_| unavailable())?
                        .issues()
                        .is_empty()
                    {
                        return Err(unavailable());
                    }
                    match ReadStore::workspace_policy_chats_list_in_snapshot(
                        &owner,
                        ReadCapabilityFact::Enabled,
                        filters,
                        &snapshot,
                    ) {
                        Ok(body) => body,
                        Err(ChatListError::InvalidLimit) => {
                            json!({"ok":false,"error":"limit must be between 1 and 200"})
                        }
                        Err(ChatListError::InvalidOffset) => {
                            json!({"ok":false,"error":"offset must be between 0 and 100000"})
                        }
                        Err(ChatListError::UnsupportedKind) => {
                            json!({"ok":false,"error":"unsupported conversation_kind"})
                        }
                        Err(ChatListError::UnsupportedAction) => {
                            json!({"ok":false,"error":"unsupported action"})
                        }
                        Err(_) => return Err(unavailable()),
                    }
                }
                PrimaryReadTool::WorkspacePolicyEvaluate => {
                    // Validate all policy/alias/join tables and retain the
                    // same snapshot for alias resolution and actual policy.
                    if !store
                        .inspect_core_read_schema()
                        .map_err(|_| unavailable())?
                        .issues()
                        .is_empty()
                    {
                        return Err(unavailable());
                    }
                    ReadStore::owner_workspace_policy_evaluate_mcp_in_snapshot(
                        &owner,
                        ReadCapabilityFact::Enabled,
                        arguments,
                        &snapshot,
                    )
                    .map_err(|_| unavailable())?
                }
                PrimaryReadTool::WorkspacePolicyGet => {
                    // Both defaults and revision come from the same
                    // validated owner-scoped core database snapshot.
                    if !store
                        .inspect_core_read_schema()
                        .map_err(|_| unavailable())?
                        .issues()
                        .is_empty()
                    {
                        return Err(unavailable());
                    }
                    let mut policy = ReadStore::owner_workspace_policy_defaults_in_snapshot(
                        &owner,
                        ReadCapabilityFact::Enabled,
                        &snapshot,
                    )
                    .map_err(|_| unavailable())?;
                    policy["ok"] = json!(true);
                    policy
                }
                PrimaryReadTool::WorkspaceClaimLog => {
                    // The claim/log schema is a separate legacy block, not
                    // part of the core list schema. Validate its exact DDL
                    // and owner keys before selecting any private row.
                    match arguments.get("event_seq").and_then(Value::as_i64) {
                        Some(event_seq) if event_seq > 0 => {
                            validate_workspace_claims_read_snapshot(&snapshot)
                                .map_err(|_| unavailable())?;
                            match ReadStore::workspace_claim_log_read_in_snapshot(
                                &owner,
                                event_seq,
                                ReadCapabilityFact::Enabled,
                                &snapshot,
                            ) {
                                Ok(body) => body,
                                Err(ClaimLogReadError::ClaimNotFound) => {
                                    json!({"ok":false,"error":"workspace claim not found"})
                                }
                                Err(_) => return Err(unavailable()),
                            }
                        }
                        _ => json!({"ok":false,"error":"event_seq must be a positive integer"}),
                    }
                }
                PrimaryReadTool::WorkspaceExclusionsList => {
                    // The exclusion and optional chat name join require the
                    // same exact owner collation and keys as the core schema.
                    if !store
                        .inspect_core_read_schema()
                        .map_err(|_| unavailable())?
                        .issues()
                        .is_empty()
                    {
                        return Err(unavailable());
                    }
                    ReadStore::workspace_exclusions_list_in_snapshot(
                        &owner,
                        ReadCapabilityFact::Enabled,
                        &snapshot,
                    )
                    .map_err(|_| unavailable())?
                }
                PrimaryReadTool::ExactCombinedSearch | PrimaryReadTool::CompanyFetch => {
                    return Err(unavailable())
                }
                PrimaryReadTool::AccountsAdd => {
                    let username = match pair {
                        PrimaryPrincipalPair::Stored(_, inner) => inner.metadata().username(),
                        PrimaryPrincipalPair::Configured(_, inner) => inner
                            .current_identity(store)
                            .map_err(|_| unavailable())?
                            .username(),
                    };
                    crate::mcp_account_onboarding::account_add_link(arguments, username)
                        .map_err(|_| unavailable())?
                }
                PrimaryReadTool::LiteralContactResolve => store
                    .owner_primary_literal_contact_in_snapshot(&owner, arguments, &snapshot)
                    .map_err(|_| unavailable())?,
                PrimaryReadTool::StoredChannelRead => {
                    // For the new literal Yandex path, prove the exact legacy
                    // local adapter fallback. A configured connector could
                    // select its own read; never substitute retained content.
                    if arguments.get("channel").and_then(Value::as_str) == Some("yandex")
                        && !policy.proves_empty_messenger_registry()
                    {
                        return Err(unavailable());
                    }
                    match store
                        .owner_primary_channel_message_in_snapshot(&owner, arguments, &snapshot)
                    {
                        Ok(body) => body,
                        Err(PlainReadError::Invalid(reason)) => json!({"ok":false,"error":reason}),
                        Err(PlainReadError::Unsupported) => return Err(forbidden()),
                        Err(PlainReadError::Unavailable) => return Err(unavailable()),
                    }
                }
                PrimaryReadTool::StoredChannelsList => {
                    // Exact legacy primary plain-list selection, not the
                    // separate richer configured HTTP GET enrichment.
                    match store.owner_primary_mcp_channels_list_in_snapshot(
                        &owner,
                        ReadCapabilityFact::Enabled,
                        arguments,
                        &snapshot,
                    ) {
                        Ok(body) => body,
                        Err(McpListError::Invalid(reason) | McpListError::Refused(reason)) => {
                            json!({"ok":false,"error":reason})
                        }
                        Err(McpListError::Unsupported) => return Err(forbidden()),
                        Err(McpListError::Unavailable) => return Err(unavailable()),
                    }
                }
            }
        } else {
            // Exact legacy required read capability failure; no triage or
            // conversations SQL, selection, provider or content on this branch.
            if matches!(tool, PrimaryReadTool::DiagnosticRead) {
                json!({"ok":false,"error":"read_capability_disabled",
                    "next_step":"Use an account or token with the required permission.",
                    "retry_allowed":false})
            } else {
                json!({"ok":false,"error":"read_capability_disabled"})
            }
        };
        if pair.current_owner(store, current_time()?, Some(tool))? != owner_id {
            return Err(unavailable());
        }
        Ok((body, read, owner_id))
    })();
    snapshot.rollback().map_err(|_| unavailable())?;
    let (body, read, owner_id) = result?;
    // Refuse a stale principal or changed preference observed after rollback
    // before serializing any private data.
    if pair.current_owner(store, current_time()?, Some(tool))? != owner_id
        || read_gate(&store.connection, &owner_id)? != read
        || pair.current_owner(store, current_time()?, Some(tool))? != owner_id
    {
        return Err(unavailable());
    }
    Ok(body)
}

/// Existing MCP surface keeps both full conversation search results and
/// its list-compatible chat aliases. Message scope has no chats field.
pub(super) fn add_list_search_chats(body: &mut Value) -> Result<(), NativeReadReply> {
    let rows = body
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(unavailable)?;
    let mut chats = Vec::with_capacity(rows.len());
    for row in rows {
        let mut chat = row.as_object().cloned().ok_or_else(unavailable)?;
        let channel = row["source"].as_str().ok_or_else(unavailable)?;
        let title = ["display_name", "identity_id", "sender"]
            .iter()
            .find_map(|key| row[*key].as_str().filter(|s| !s.is_empty()))
            .unwrap_or("");
        let preview = row["preview"].as_str().ok_or_else(unavailable)?;
        let unread = row["unread_count"].as_i64().ok_or_else(unavailable)?;
        chat.insert("channel".into(), json!(channel));
        chat.insert("title".into(), json!(title));
        chat.insert("last_message_snippet".into(), json!(preview));
        chat.insert("unread".into(), json!(unread));
        chats.push(Value::Object(chat));
    }
    body["chats"] = json!(chats);
    Ok(())
}
