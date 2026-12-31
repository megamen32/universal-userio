//! Actual private source receiver for the finite existing primary MCP owner reads.
//! Only the explicit loopback raw transport, no default/public listener,
//! selected external origin, or handler advertisement.
//! The exact legacy absent-Origin branch does not look up a base URL.
//! A present Origin, possible account-link credential, unknown static
//! registrations, any proxy result, or unsupported principal stays refused.
use super::{NativeReadReply, NativeReadRuntimeHandle};
use crate::{
    auth_startup_config::SelectedAuthStartup,
    configured_auth_match::ProxyRouteEligibility,
    owner_read_router::{project_capability_status, validate_preference_schema},
    read_process_startup::raw_configured_transport::{
        raw_http_head::{PendingPrimaryMcp, RawRequestHead},
        receive_refusal,
    },
    AdmittedOwner, ReadStore,
};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};
use userio_core::{
    mcp_compaction::compact_tool_result,
    primary_mcp_arguments::{
        integer_type_error_hint, normalize_read_tool_call_arguments, normalize_tool_call,
    },
    primary_mcp_transport::{observe_frame_without_origin, FrameHeaders},
    StoredRestrictionScope,
};

#[path = "primary_mcp_principal.rs"]
mod principal;
pub(super) use principal::PrimaryPrincipalPair;
#[path = "primary_mcp_read_body.rs"]
mod read_body;
use read_body::{add_list_search_chats, read_primary_body};
#[path = "primary_mcp_runtime_methods.rs"]
mod runtime_methods;
#[path = "primary_mcp_triage_write.rs"]
mod triage_write;

const MODERN: &str = "2026-07-28";

#[derive(Clone, Copy)]
pub(super) enum PrimaryReadTool {
    Triage,
    StoredChannelsList,
    StoredChannelRead,
    ExactCombinedSearch,
    CompanyFetch,
    LiteralContactResolve,
    AccountsAdd,
    WorkspaceExclusionsList,
    WorkspaceClaimLog,
    WorkspacePolicyGet,
    WorkspacePolicyEvaluate,
    WorkspacePolicyChatsList,
    StoredInbox,
    WorkspacePoll,
    UnreadResource,
    RecentConversationsResource,
    ProfileShareList,
    ProfileShareAudit,
    DiagnosticRead,
    StoredSmsEvents,
}

impl PrimaryReadTool {
    fn select(request: &Value) -> Result<Self, NativeReadReply> {
        match request.get("method").and_then(Value::as_str) {
            Some("resources/read") => {
                return match request.pointer("/params/uri").and_then(Value::as_str) {
                    Some("userio://inbox/unread") => Ok(Self::UnreadResource),
                    Some("userio://conversations") => Ok(Self::RecentConversationsResource),
                    _ => Err(forbidden()),
                };
            }
            Some("tools/call") => (),
            _ => return Err(forbidden()),
        }
        match request.pointer("/params/name").and_then(Value::as_str) {
            Some("userio.workspace.triage.get") => Ok(Self::Triage),
            Some("userio.channels.list") => Ok(Self::StoredChannelsList),
            Some("userio.channels.read") => Ok(Self::StoredChannelRead),
            Some("userio.channels.search") => Ok(Self::ExactCombinedSearch),
            Some("fetch") => Ok(Self::CompanyFetch),
            Some("userio.contacts.resolve") => Ok(Self::LiteralContactResolve),
            Some("userio.accounts.add") => Ok(Self::AccountsAdd),
            Some("userio.workspace.exclusions.list") => Ok(Self::WorkspaceExclusionsList),
            Some("userio.workspace.claim_log") => Ok(Self::WorkspaceClaimLog),
            Some("userio.workspace.policy.get") => Ok(Self::WorkspacePolicyGet),
            Some("userio.workspace.policy.evaluate") => Ok(Self::WorkspacePolicyEvaluate),
            Some("userio.workspace.policy.chats.list") => Ok(Self::WorkspacePolicyChatsList),
            Some("userio.inbox.list_new") => Ok(Self::StoredInbox),
            Some("userio.workspace.poll") => Ok(Self::WorkspacePoll),
            Some("userio.profile_share.list") => Ok(Self::ProfileShareList),
            Some("userio.profile_share.audit") => Ok(Self::ProfileShareAudit),
            Some("userio.diagnostic.get") => Ok(Self::DiagnosticRead),
            Some("userio.messenger.events") => Ok(Self::StoredSmsEvents),
            _ => Err(forbidden()),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Triage => "userio.workspace.triage.get",
            Self::StoredChannelsList => "userio.channels.list",
            Self::StoredChannelRead => "userio.channels.read",
            Self::ExactCombinedSearch => "userio.channels.search",
            Self::CompanyFetch => "fetch",
            Self::LiteralContactResolve => "userio.contacts.resolve",
            Self::AccountsAdd => "userio.accounts.add",
            Self::WorkspaceExclusionsList => "userio.workspace.exclusions.list",
            Self::WorkspaceClaimLog => "userio.workspace.claim_log",
            Self::WorkspacePolicyGet => "userio.workspace.policy.get",
            Self::WorkspacePolicyEvaluate => "userio.workspace.policy.evaluate",
            Self::WorkspacePolicyChatsList => "userio.workspace.policy.chats.list",
            Self::StoredInbox => "userio.inbox.list_new",
            Self::WorkspacePoll => "userio.workspace.poll",
            Self::ProfileShareList => "userio.profile_share.list",
            Self::ProfileShareAudit => "userio.profile_share.audit",
            Self::DiagnosticRead => "userio.diagnostic.get",
            Self::StoredSmsEvents => "userio.messenger.events",
            Self::UnreadResource | Self::RecentConversationsResource => "resources/read",
        }
    }

    fn resource_uri(self) -> Option<&'static str> {
        match self {
            Self::UnreadResource => Some("userio://inbox/unread"),
            Self::RecentConversationsResource => Some("userio://conversations"),
            _ => None,
        }
    }

    // Exact ordered keys from the existing legacy ToolSpec. The read-only
    // normalizer drops unknown fields with an explicit warning; no field can
    // choose an owner or widen the selected stored adapter scope.
    fn known_arguments(self) -> &'static str {
        match self {
            Self::Triage | Self::WorkspaceExclusionsList | Self::WorkspacePolicyGet | Self::ProfileShareList => "",
            Self::WorkspaceClaimLog => "event_seq",
            Self::ProfileShareAudit => "share_id",
            Self::DiagnosticRead => "conversation_id",
            Self::WorkspacePolicyEvaluate => "conversation_id",
            Self::WorkspacePolicyChatsList => "source, account_ref, peer_id, conversation_kind, action, query, limit, offset",
            Self::StoredInbox => "limit, channel, ignored_chats",
            Self::WorkspacePoll => "after, limit",
            Self::StoredSmsEvents => "account_ref, after, limit",
            Self::UnreadResource | Self::RecentConversationsResource => "",
            Self::StoredChannelRead => "channel, chat_id, message_id, before_id, history_limit, ignored_chats, include_images",
            Self::LiteralContactResolve => "account_ref, identifier",
            Self::AccountsAdd => "provider",
            Self::CompanyFetch => "id",
            Self::ExactCombinedSearch => "query, search, channel, scope, mode, match_type, conversation_ids, conversation_id, message_id, account_ref, offset, limit, ignored_chats",
            Self::StoredChannelsList =>
                "channel, limit, ignored_chats, search, scope, mode, match_type, offset, conversation_ids, account_ref",
        }
    }
}

fn unavailable() -> NativeReadReply {
    NativeReadReply {
        status: 503,
        body: json!({"error":"primary MCP service unavailable"}),
    }
}

fn forbidden() -> NativeReadReply {
    NativeReadReply {
        status: 403,
        body: json!({"error":"forbidden"}),
    }
}

fn invalid_frame() -> NativeReadReply {
    NativeReadReply {
        status: 400,
        body: json!({"error":"primary MCP request unsupported"}),
    }
}

fn current_time() -> Result<f64, NativeReadReply> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .map_err(|_| unavailable())
}

// Only actual raw head parser observations can enter the socket handler;
// parser separately refuses duplicates for these security-relevant fields.
fn header<'r>(head: &'r RawRequestHead, name: &str) -> Option<&'r str> {
    head.header_pairs()
        .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value))
}

// account_links.inbound fullmatches the exact Bearer, 32 lower hexadecimal
// bytes, one literal dot and 64 lower hexadecimal bytes before HMAC/row access.
// A syntactically possible linked credential must never reach normal owner
// admission without executing that real inbound verifier. Nonmatches prove
// only the negative branch; no secret, link row or raw token is retained.
fn possible_link_bearer(presented: &str) -> bool {
    let Some(token) = presented.strip_prefix("Bearer ") else {
        return false;
    };
    let Some((id, digest)) = token.split_once('.') else {
        return false;
    };
    fn lower_hex(value: &str, len: usize) -> bool {
        value.len() == len
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
    lower_hex(id, 32) && lower_hex(digest, 64)
}

fn read_gate(db: &Connection, user: &str) -> Result<bool, NativeReadReply> {
    // The legacy absent preference means enabled only with the actual fixed
    // valid table. A malformed schema is not an absent preference.
    validate_preference_schema(db).map_err(|_| unavailable())?;
    let raw: Option<String> = db.query_row(
        "SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key='capability:read' COLLATE BINARY",
        [user], |row| row.get(0),
    ).optional().map_err(|_| unavailable())?;
    Ok(project_capability_status(raw.as_deref()))
}

fn response(
    request: &Value,
    tool: PrimaryReadTool,
    body: Value,
    ignored: &[String],
    compact: bool,
) -> Result<NativeReadReply, NativeReadReply> {
    tool_response(
        request,
        tool.name(),
        tool.known_arguments(),
        body,
        ignored,
        compact,
    )
}

fn tool_response(
    request: &Value,
    name: &str,
    known_arguments: &str,
    mut body: Value,
    ignored: &[String],
    compact: bool,
) -> Result<NativeReadReply, NativeReadReply> {
    if !ignored.is_empty() {
        body["warnings"] = json!(ignored
            .iter()
            .map(|name| format!(
                "field {name} is unknown and was ignored; known: {}",
                known_arguments
            ))
            .collect::<Vec<_>>());
    }
    if compact {
        body = compact_tool_result(Some(name), &body).ok_or_else(unavailable)?;
    }
    let mut result = json!({
        "content":[{"type":"text","text":body.to_string()}],
        "isError":body.get("ok").and_then(Value::as_bool)==Some(false),
        "structuredContent":body,
    });
    let modern = request
        .pointer("/params/_meta/io.modelcontextprotocol~1protocolVersion")
        .and_then(Value::as_str)
        == Some(MODERN);
    if modern {
        result["resultType"] = json!("complete");
        result["_meta"] = json!({"io.modelcontextprotocol/serverInfo":{
            "name":"universal-userio","version":"0.2.0"
        }});
    }
    Ok(NativeReadReply {
        status: 200,
        body: json!({"jsonrpc":"2.0","id":request["id"],"result":result}),
    })
}

fn resource_response(request: &Value, uri: &str, body: Value) -> NativeReadReply {
    if body.get("ok").and_then(Value::as_bool) == Some(false) {
        return NativeReadReply {
            status: 200,
            body: json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32003,"message":"read capability disabled"}}),
        };
    }
    let mut result =
        json!({"contents":[{"uri":uri,"mimeType":"application/json","text":body.to_string()}]});
    if request
        .pointer("/params/_meta/io.modelcontextprotocol~1protocolVersion")
        .and_then(Value::as_str)
        == Some(MODERN)
    {
        result["resultType"] = json!("complete");
        result["_meta"] = json!({"io.modelcontextprotocol/serverInfo":{"name":"universal-userio","version":"0.2.0"}});
    }
    NativeReadReply {
        status: 200,
        body: json!({"jsonrpc":"2.0","id":request["id"],"result":result}),
    }
}

impl NativeReadRuntimeHandle {
    pub(in super::super) fn serve_private_primary_mcp_pending(
        &self,
        policy: &SelectedAuthStartup,
        pending: PendingPrimaryMcp<'_>,
    ) -> NativeReadReply {
        match finish_private_primary_mcp_pending(
            self.service().store(),
            None,
            Some(&self.search_text_coverage_cache),
            policy,
            pending,
        ) {
            Ok(reply) | Err(reply) => reply,
        }
    }
}

fn finish_private_primary_mcp_pending(
    store: &ReadStore,
    writer: Option<&mut Connection>,
    search_cache: Option<
        &std::cell::RefCell<super::configured_search_admission::TextCoverageCache>,
    >,
    policy: &SelectedAuthStartup,
    pending: PendingPrimaryMcp<'_>,
) -> Result<NativeReadReply, NativeReadReply> {
    // The raw dispatch has already consumed and retained the only head
    // on this exact stream. Never re-read it or classify another socket.

    // Legacy POST first checks configured inbound OR account-link inbound.
    // Empty configured registrations are the existing retained positive
    // observation for static nonmatches. Link-shaped raw credentials
    // need the missing real link verifier, never a fallback principal.
    let inbound = policy
        .empty_inbound_registration_witness()
        .ok_or_else(unavailable)?;
    if !inbound.proves_no_inbound_match_for(policy) {
        return Err(unavailable());
    }
    let presented = header(pending.head(), "Authorization").ok_or_else(unavailable)?;
    if possible_link_bearer(presented) {
        return Err(unavailable());
    }
    // Exact legacy absent/empty-Origin early return; any actual Origin
    // must await trusted deployment base provenance. No Host/Forwarded
    // interpretation or trusted-proxy shortcut is used here.
    if header(pending.head(), "Origin").is_some_and(|origin| !origin.is_empty()) {
        return Err(forbidden());
    }
    // The narrow caller currently returns one JSON response, not SSE.
    if header(pending.head(), "Accept").is_some_and(|accept| accept.contains("text/event-stream")) {
        return Err(unavailable());
    }

    let now = current_time()?;
    // Exact legacy primary POST has both outer restricted and inner
    // authenticated principal observations, neither allows proxy.
    let headers: Vec<_> = pending.head().header_pairs().collect();
    let outer = store
        .observe_http_credentials(policy, &headers, now, Some(ProxyRouteEligibility::Denied))
        .map_err(|_| unavailable())?
        .ok_or_else(unavailable)?;
    let inner = store
        .observe_http_credentials(policy, &headers, now, Some(ProxyRouteEligibility::Denied))
        .map_err(|_| unavailable())?
        .ok_or_else(unavailable)?;
    let pair = PrimaryPrincipalPair::from_observations(&outer, &inner)?;
    pair.current_owner(store, now, None)?;
    // Both actual matched observations must describe one permitted
    // principal before waiting for this same single-use TCP body.
    drop(headers);
    let received = pending.read_body().map_err(receive_refusal)?;
    let head = received.head();
    let declared_len = header(head, "Content-Length")
        .and_then(|value| value.trim_end_matches([' ', '\t']).parse::<u64>().ok())
        .ok_or_else(invalid_frame)?;
    let request = observe_frame_without_origin(
        FrameHeaders {
            origin: header(head, "Origin"),
            version: header(head, "Mcp-Protocol-Version"),
            content_type: header(head, "Content-Type"),
            method: header(head, "Mcp-Method"),
            name: header(head, "Mcp-Name"),
            proxy_allowed: false,
        },
        declared_len,
        received.body(),
    )
    .map_err(|_| invalid_frame())?;
    if let Some(reply) = runtime_methods::maybe_runtime_reply(store, &pair, &request)? {
        if !inbound.proves_no_inbound_match_for(policy) {
            return Err(unavailable());
        }
        return Ok(reply);
    }
    if let Some(operation) = triage_write::select_write(&request) {
        if !inbound.proves_no_inbound_match_for(policy) {
            return Err(unavailable());
        }
        // The ordinary runtime supplies no writer; the selected restored
        // stage supplies its actual committed and custody-checked writer.
        // Both preserve the same operation admission and send gate.
        let reply = triage_write::serve_write(
            store,
            &pair,
            &request,
            operation,
            header(head, "Authorization").ok_or_else(unavailable)?,
            header(head, "Sec-Fetch-Site") != Some("same-origin"),
            policy,
            writer,
        )?;
        if !inbound.proves_no_inbound_match_for(policy) {
            return Err(unavailable());
        }
        return Ok(reply);
    }
    let tool = PrimaryReadTool::select(&request)?;
    if !pair.accepts_tool(tool) {
        return Err(forbidden());
    }
    if let Some(uri) = tool.resource_uri() {
        if !inbound.proves_no_inbound_match_for(policy) {
            return Err(unavailable());
        }
        let body = read_primary_body(store, policy, &pair, tool, &json!({}))?;
        return Ok(resource_response(&request, uri, body));
    }

    // A service identity is not a PersonalFull token. The exact service
    // allowlist above binds pure argument validation separately from the
    // stored-token restricted-tail branch. No owner in request arguments.
    let (arguments, ignored) = if pair.is_configured() {
        normalize_read_tool_call_arguments(&request)
    } else {
        normalize_tool_call(&request, StoredRestrictionScope::PersonalFull)
    }
    .map_err(|error| {
        let mut reply = invalid_frame();
        if let Some(hint) = integer_type_error_hint(&request, &error) {
            reply.body["error"] = json!(hint);
        }
        reply
    })?;
    match (tool, arguments.as_object()) {
        (
            PrimaryReadTool::Triage
            | PrimaryReadTool::WorkspaceExclusionsList
            | PrimaryReadTool::WorkspacePolicyGet
            | PrimaryReadTool::ProfileShareList,
            Some(args),
        ) if args.is_empty() => (),
        (PrimaryReadTool::DiagnosticRead, Some(args))
            if args.len() == 1 && args.contains_key("conversation_id") => (),
        (PrimaryReadTool::ProfileShareAudit, Some(args))
            if args.len() == 1 && args.contains_key("share_id") => (),
        (PrimaryReadTool::AccountsAdd, Some(args))
            if args.len() <= 1 && args.keys().all(|k| k == "provider") =>
        {
            ()
        }
        (PrimaryReadTool::LiteralContactResolve, Some(args))
            if args.len() == 2
                && args.contains_key("account_ref")
                && args.contains_key("identifier") =>
        {
            ()
        }
        (PrimaryReadTool::WorkspaceClaimLog, Some(args))
            if args.len() == 1 && args.contains_key("event_seq") =>
        {
            ()
        }
        (PrimaryReadTool::WorkspacePolicyEvaluate, Some(args))
            if args.len() == 1 && args.contains_key("conversation_id") =>
        {
            ()
        }
        (
            PrimaryReadTool::StoredChannelsList
            | PrimaryReadTool::StoredChannelRead
            | PrimaryReadTool::ExactCombinedSearch
            | PrimaryReadTool::CompanyFetch
            | PrimaryReadTool::WorkspacePolicyChatsList
            | PrimaryReadTool::StoredInbox
            | PrimaryReadTool::WorkspacePoll
            | PrimaryReadTool::StoredSmsEvents,
            Some(_),
        ) => (),
        _ => return Err(forbidden()),
    }
    if !inbound.proves_no_inbound_match_for(policy) {
        return Err(unavailable());
    }
    let list_search = matches!(tool, PrimaryReadTool::StoredChannelsList)
        && arguments
            .get("search")
            .and_then(Value::as_str)
            .is_some_and(|s| {
                !s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
                    .is_empty()
            });
    let body = if matches!(tool, PrimaryReadTool::CompanyFetch) {
        company_fetch::fetch(
            store,
            search_cache.ok_or_else(unavailable)?,
            &pair,
            &arguments,
        )?
    } else if matches!(tool, PrimaryReadTool::ExactCombinedSearch) || list_search {
        let owner = pair.current_exact_search_owner(store, tool)?;
        let cache = search_cache.ok_or_else(unavailable)?;
        let mut body = super::configured_search_admission::primary_exact_mcp_search(
            store, cache, &pair, tool, &arguments,
        )?;
        if pair.current_owner(store, current_time()?, Some(tool))? != owner {
            return Err(unavailable());
        }
        if list_search && body.get("scope").and_then(Value::as_str) == Some("conversation") {
            add_list_search_chats(&mut body)?;
        }
        body
    } else {
        read_primary_body(store, policy, &pair, tool, &arguments)?
    };
    let compact = header(head, "Sec-Fetch-Site") != Some("same-origin");
    response(&request, tool, body, &ignored, compact)
}

#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    any(target_env = "gnu", target_env = "musl"),
    feature = "audited-writer-sqlite"
))]
pub(in super::super) fn serve_staged_primary_pending(
    writer: &mut super::ActivatedPrimaryStage,
    policy: &SelectedAuthStartup,
    pending: PendingPrimaryMcp<'_>,
) -> NativeReadReply {
    match writer.with_primary_runtime(|runtime, connection| {
        finish_private_primary_mcp_pending(
            runtime.service().store(),
            Some(connection),
            Some(&runtime.search_text_coverage_cache),
            policy,
            pending,
        )
    }) {
        Ok(Ok(reply) | Err(reply)) => reply,
        Err(_) => unavailable(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_dynamic_link_lexical_gate() {
        let token = format!("Bearer {}.{}", "a".repeat(32), "b".repeat(64));
        assert!(possible_link_bearer(&token));
        for value in [
            format!("{token} "),
            token.to_uppercase(),
            "Bearer fictional".to_owned(),
            format!("Bearer  {}.{}", "a".repeat(32), "b".repeat(64)),
        ] {
            assert!(!possible_link_bearer(&value));
        }
    }
}

#[path = "primary_company_fetch.rs"]
mod company_fetch;
