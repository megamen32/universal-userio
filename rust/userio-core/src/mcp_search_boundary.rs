//! Private next-gate check for the exact existing userio.channels.search
//! operation. The real HTTP/stdio authority adapter is not yet available.
//! No receipt constructor from request values or cross-crate auth export.
use super::{
    restrict_http, restrict_mcp_tail, GateDecision, HttpRestrictionStage, PrincipalRestrictions,
};
use serde_json::Value;
use std::collections::BTreeSet;

const TOOL: &str = "userio.channels.search";
const KNOWN_ARGS: &[&str] = &[
    "query",
    "conversation_id",
    "message_id",
    "channel",
    "scope",
    "mode",
    "match_type",
    "account_ref",
    "conversation_ids",
    "limit",
    "offset",
    "ignored_chats",
];

#[derive(Clone, Copy)]
enum OuterObservation {
    VerifiedNoInboundAndOriginAllowed,
    InboundDenied,
    OriginDenied,
    Unverified,
}

/// Original authenticated restriction facts, not a reconstruction from JSON
/// or a role string. Direct ownership still requires its own trusted result.
struct PrincipalObservation {
    restrictions: PrincipalRestrictions,
    service_account: bool,
    messenger_grants_present: bool,
    direct_owner_verified: bool,
}

struct CapabilityObservation<'a> {
    principal: &'a PrincipalObservation,
    request: &'a Value,
    read: bool,
    download: bool,
}

/// The actual existing transport validates arguments (including lossless
/// conversions and unknown read-only field warnings) before dispatch. Retain
/// the exact observed result rather than treating raw arguments as validated.
enum TransportObservation<'a> {
    Verified {
        request: &'a Value,
        arguments: &'a Value,
        ignored_fields: &'a [String],
    },
    Rejected,
    Unverified,
}

/// No production constructor: only the owned tests have an actual fictional
/// receipt. Future authority must supply both independent principal stages,
/// transport observation, principal-bound capability and ignored-chat result.
struct VerifiedDispatchObservation<'a> {
    request: &'a Value,
    outer: OuterObservation,
    outer_restrictions: Option<&'a PrincipalRestrictions>,
    authenticated: Option<&'a PrincipalObservation>,
    transport: TransportObservation<'a>,
    capabilities: Option<CapabilityObservation<'a>>,
    observed_ignored: Option<&'a BTreeSet<String>>,
}

enum SearchDispatchDecision<'a> {
    Unavailable,
    Unsupported,
    Refused(&'static str),
    InvalidRequest,
    InvalidParams,
    Notification,
    TransportRejected,
    ContinueToNextGate(VerifiedSearchDispatch<'a>),
}

/// This only carries immutable existing verified observations to the next
/// parser gate. It cannot grant permissions, create an owner or open a store.
struct VerifiedSearchDispatch<'a> {
    request: &'a Value,
    principal: &'a PrincipalObservation,
    arguments: &'a Value,
    ignored_fields: &'a [String],
    ignored_chats: &'a BTreeSet<String>,
    download: bool,
}

fn legacy_strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}'))
}

fn ignored_chats(args: &serde_json::Map<String, Value>) -> Result<BTreeSet<String>, &'static str> {
    let mut result = BTreeSet::new();
    if let Some(value) = args.get("ignored_chats") {
        let values = value
            .as_array()
            .filter(|v| v.len() <= 100)
            .ok_or("ignored_chats must be an array of at most 100 chat ids")?;
        for entry in values {
            let item = entry
                .as_str()
                .map(legacy_strip)
                .filter(|s| !s.is_empty())
                .ok_or("ignored_chats must contain non-empty chat ids")?;
            result.insert(item.to_owned());
        }
    }
    Ok(result)
}

fn check_mcp_search_dispatch<'a>(
    request: &Value,
    verified: Option<&'a VerifiedDispatchObservation<'a>>,
) -> SearchDispatchDecision<'a> {
    use SearchDispatchDecision::*;
    let Some(verified) = verified else {
        return Unavailable;
    };
    if !std::ptr::eq(request, verified.request) {
        return Unavailable;
    }
    match verified.outer {
        OuterObservation::InboundDenied => return Refused("inbound_scope_denied"),
        OuterObservation::OriginDenied => return Refused("origin_not_allowed"),
        OuterObservation::Unverified => return Unavailable,
        OuterObservation::VerifiedNoInboundAndOriginAllowed => {}
    }
    // Existing outer route is POST /mcp, not a raw URI or route request flag.
    if let GateDecision::Reject { error, .. } = restrict_http(
        HttpRestrictionStage::PostOuter,
        "/mcp",
        verified.outer_restrictions,
    ) {
        return Refused(error);
    }
    let Some(principal) = verified.authenticated else {
        return Refused("unauthorized");
    };
    // The existing JSON-RPC transport tests request version/id/params first.
    if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return InvalidRequest;
    }
    if request.get("id").map_or(true, Value::is_null) {
        return Notification;
    }
    if request.get("method").and_then(Value::as_str) != Some("tools/call") {
        return Unsupported;
    }
    let Some(params) = request.get("params").and_then(Value::as_object) else {
        return InvalidParams;
    };
    let Some(name) = params
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return TransportRejected;
    };
    if name != TOOL {
        return Unsupported;
    }
    if params.get("arguments").is_some_and(|v| !v.is_object()) {
        return TransportRejected;
    }
    let (arguments, ignored_fields) = match &verified.transport {
        TransportObservation::Rejected => return TransportRejected,
        TransportObservation::Unverified => return Unavailable,
        TransportObservation::Verified {
            request: observed_request,
            arguments,
            ignored_fields,
        } => {
            if !std::ptr::eq(request, *observed_request) {
                return Unavailable;
            }
            (*arguments, *ignored_fields)
        }
    };
    let Some(args) = arguments.as_object() else {
        return Unavailable;
    };
    if args.keys().any(|key| !KNOWN_ARGS.contains(&key.as_str()))
        || ignored_fields
            .iter()
            .any(|key| KNOWN_ARGS.contains(&key.as_str()) || args.contains_key(key))
    {
        return Unavailable;
    }
    // Scoped messenger dispatch happens BEFORE the ordinary restriction
    // tail. Never flatten its grants into a direct-owner next gate.
    if principal.messenger_grants_present {
        return Unsupported;
    }
    if let Some(error) = restrict_mcp_tail(&principal.restrictions, name) {
        return Refused(error);
    }
    // Service/visitor/delegated authority may be legitimate in legacy paths
    // but no actual native adapter proves direct-owner binding yet.
    if principal.service_account || !principal.direct_owner_verified {
        return Unsupported;
    }
    let Some(capabilities) = verified.capabilities.as_ref() else {
        return Unavailable;
    };
    if !std::ptr::eq(capabilities.principal, principal)
        || !std::ptr::eq(capabilities.request, request)
    {
        return Unavailable;
    }
    if !capabilities.read {
        return Refused("read_capability_disabled");
    }
    let ignored = match ignored_chats(args) {
        Ok(v) => v,
        Err(error) => return Refused(error),
    };
    let Some(observed_ignored) = verified.observed_ignored else {
        return Unavailable;
    };
    if &ignored != observed_ignored {
        return Unavailable;
    }
    // Only the existing native combined exact message/text slice may reach
    // its next parser. Broader valid legacy operations remain unavailable.
    if args.get("scope").and_then(Value::as_str) != Some("message")
        || args.get("mode").and_then(Value::as_str) != Some("text")
        || args.get("match_type").and_then(Value::as_str) != Some("exact")
        || ["conversation_id", "message_id"].iter().any(|key| {
            args.get(*key).is_some_and(|v| {
                !v.is_null() && v.as_str().map_or(true, |s| !legacy_strip(s).is_empty())
            })
        })
    {
        return Unsupported;
    }
    ContinueToNextGate(VerifiedSearchDispatch {
        request: verified.request,
        principal,
        arguments,
        ignored_fields,
        ignored_chats: observed_ignored,
        download: capabilities.download,
    })
}

#[cfg(test)]
#[path = "mcp_search_boundary_tests.rs"]
mod tests;
