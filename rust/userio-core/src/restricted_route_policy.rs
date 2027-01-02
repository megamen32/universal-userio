//! Pure restriction predicates from token_permissions.py and the ordered HTTP
//! restriction gates in http_api.py. No credential processing, route selection,
//! grant loading or admission. A passing gate means only "check the next gate".

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PrincipalRestrictions {
    pub(crate) meeting_recorder: bool,
    // Preserve None versus Some(empty) from the verified principal.
    pub(crate) messenger_accounts_present: bool,
    pub(crate) read_only: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HttpRestrictionStage {
    GetOuter,
    GetAuthenticated,
    PostOuter,
    PatchOuter,
    DeleteOuter,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum GateDecision {
    ContinueToNextGate,
    Reject { status: u16, error: &'static str },
}

const fn reject(error: &'static str) -> GateDecision {
    GateDecision::Reject { status: 403, error }
}

// Source-compatible restriction predicates. They operate on the path already
// parsed by the existing boundary, not a raw URI or a dispatchable route.
fn meeting_recorder_http_allowed(method: &str, path: &str) -> bool {
    if path == "/mcp" {
        return matches!(method, "GET" | "POST" | "DELETE");
    }
    let parts: Vec<_> = path.split('/').collect();
    if !parts.starts_with(&["", "v1", "meetings", "telemost"]) {
        return false;
    }
    match parts.as_slice() {
        [_, _, _, _] => matches!(method, "GET" | "POST"),
        [_, _, _, _, id] if !id.is_empty() => method == "GET",
        [_, _, _, _, id, "stop"] if !id.is_empty() => method == "POST",
        [_, _, _, _, id, "audio", track] if !id.is_empty() && !track.is_empty() => method == "GET",
        _ => false,
    }
}

fn read_only_http_allowed(method: &str, path: &str) -> bool {
    if path == "/mcp" {
        return matches!(method, "GET" | "POST");
    }
    if method != "GET" {
        return false;
    }
    if matches!(
        path,
        "/v1/accounts"
            | "/v1/conversations"
            | "/v1/search"
            | "/v1/runtime"
            | "/v1/workspace/events"
            | "/v1/inbox"
            | "/v1/drafts/pending"
    ) {
        return true;
    }
    let parts: Vec<_> = path.split('/').collect();
    if path.starts_with("/v1/exports/") && parts.len() == 4 && !parts[3].is_empty() {
        return true;
    }
    if (path.starts_with("/v1/calls/matrix/") || path.starts_with("/v1/calls/telegram/"))
        && parts.len() == 5
    {
        return true;
    }
    if path.starts_with("/v1/meetings/telemost") && matches!(parts.len(), 4 | 5 | 7) {
        return true;
    }
    if !parts.starts_with(&["", "v1", "conversations"]) || parts.len() < 4 || parts[3].is_empty() {
        return false;
    }
    match parts.as_slice() {
        [_, _, _, _] => true,
        [_, _, _, _, "call-audio", message, "caller" | "assistant"] => !message.is_empty(),
        [_, _, _, _, "phone-history" | "secretary" | "analysis-policy"] => true,
        [_, _, _, _, "media", message] | [_, _, _, _, "media", message, "raw"] => {
            !message.is_empty()
        }
        _ => false,
    }
}

/// Exact stage ordering, not a general HTTP permission check. The caller must
/// separately run inbound connector, origin, special route, actual principal
/// resolution, capability and method/route-specific checks. Missing principal
/// can pass only the outer restriction stage; authenticated GET explicitly
/// rejects it. For GET the two stages use the two existing _principal calls.
pub(crate) fn restrict_http(
    stage: HttpRestrictionStage,
    path: &str,
    principal: Option<&PrincipalRestrictions>,
) -> GateDecision {
    use GateDecision::ContinueToNextGate;
    use HttpRestrictionStage::*;
    if stage == GetAuthenticated {
        return match principal {
            None => GateDecision::Reject {
                status: 401,
                error: "unauthorized",
            },
            Some(p) if p.read_only && !read_only_http_allowed("GET", path) => {
                reject("read_only_token")
            }
            Some(_) => ContinueToNextGate,
        };
    }
    let Some(p) = principal else {
        return ContinueToNextGate;
    };
    let method = match stage {
        GetOuter => "GET",
        PostOuter => "POST",
        PatchOuter => "PATCH",
        DeleteOuter => "DELETE",
        GetAuthenticated => unreachable!(),
    };
    if p.meeting_recorder && !meeting_recorder_http_allowed(method, path) {
        return reject("meeting_recording_scope_only");
    }
    if p.messenger_accounts_present && (matches!(stage, PatchOuter | DeleteOuter) || path != "/mcp")
    {
        return reject("messenger_scope_only");
    }
    if stage != GetOuter && p.read_only && !read_only_http_allowed(method, path) {
        return reject("read_only_token");
    }
    ContinueToNextGate
}

const READ_ONLY_TOOLS: &[&str] = &[
    "search",
    "fetch",
    "userio.messenger.has_contacted",
    "userio.meetings.matrix.get",
    "userio.meetings.telemost.get",
    "userio.calls.matrix.get",
    "userio.calls.telegram.get",
    "userio.calls.dion.get",
    "userio.messenger.account_read",
    "userio.messenger.events",
    "userio.messenger.forum_topics.list",
    "userio.messenger.capabilities",
    "userio.messenger.history",
    "userio.messenger.get",
    "userio.messenger.resolve",
    "userio.messenger.media",
    "userio.accounts.list",
    "userio.channels.list",
    "userio.channels.search",
    "userio.channels.export",
    "userio.channels.read",
    "userio.channels.download",
    "userio.inbox.list_new",
    "userio.conversation.get",
    "userio.workspace.poll",
    "userio.workspace.claim_log",
    "userio.workspace.exclusions.list",
    "userio.workspace.policy.get",
    "userio.workspace.policy.chats.list",
    "userio.workspace.policy.evaluate",
    "userio.workspace.triage.get",
];

const MEETING_RECORDING_TOOLS: &[&str] = &[
    "userio.meetings.matrix.start",
    "userio.meetings.matrix.stop",
    "userio.meetings.telemost.start",
    "userio.meetings.matrix.get",
    "userio.meetings.telemost.get",
    "userio.meetings.telemost.stop",
];

/// Only the restricted tail of MCP dispatch, after the earlier special/grant
/// branches in the Python implementation. Passing this tail must never select
/// or execute an MCP tool. Other scope/capability/operation checks still apply.
pub(crate) fn restrict_mcp_tail(p: &PrincipalRestrictions, name: &str) -> Option<&'static str> {
    if p.meeting_recorder && !MEETING_RECORDING_TOOLS.contains(&name) {
        return Some("meeting_recording_scope_only");
    }
    if p.messenger_accounts_present
        && ![
            "userio.messenger.",
            "userio.calls.telegram.",
            "userio.calls.dion.",
        ]
        .iter()
        .any(|prefix| name.starts_with(*prefix))
    {
        return Some("messenger_scope_only");
    }
    if p.read_only && !READ_ONLY_TOOLS.contains(&name) {
        return Some("read_only_token");
    }
    None
}

#[cfg(test)]
#[path = "restricted_route_policy_tests.rs"]
mod tests;

// Private MCP search dispatch observation gate, no public auth bridge.
#[path = "mcp_search_boundary.rs"]
mod mcp_search_boundary;

// Private descriptor slice, never an advertised MCP route.
#[path = "mcp_read_catalog.rs"]
mod mcp_read_catalog;
