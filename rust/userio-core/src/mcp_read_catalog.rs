//! Exact legacy read-only descriptor metadata, not a tool registry or
//! authority. Full-schema handler support must be observed independently;
//! partial implementations (e.g. exact-only search) cannot be advertised.
//! No production receipt issuer or public tools/list route exists here.
use super::{restrict_mcp_tail, PrincipalRestrictions};
use serde_json::{json, Value};
use std::collections::BTreeSet;

// Exact ToolSpec.as_dict() from the legacy ordered catalog. These descriptors
// all require read, and appear in both the credential read-only allowlist and
// the independent reviewed read-only annotation set.
pub(crate) const LEGACY_DESCRIPTORS: &str = r#"[
{"name":"userio.channels.list","description":"List this user's chats across connected channels, or search their retained history when a search query is given. Read chats from the MCP CallToolResult `structuredContent.chats` array (or `chats` if your client unwraps it); do not assume `chats` is a top-level property on the MCP wrapper.","inputSchema":{"type":"object","properties":{"channel":{"type":"string","enum":["mail","gmail","telegram","whatsapp","matrix","vk","sms","chatgpt","max","yandex","dion"]},"limit":{"type":"integer","minimum":1,"maximum":100},"ignored_chats":{"type":"array","items":{"type":"string"},"maxItems":100},"search":{"type":"string","minLength":2,"maxLength":256},"scope":{"type":"string","enum":["conversation","message"]},"mode":{"type":"string","enum":["text","semantic","hybrid"]},"match_type":{"type":"string","enum":["all","exact","fuzzy"]},"offset":{"type":"integer","minimum":0},"conversation_ids":{"type":"array","items":{"type":"string","maxLength":128},"maxItems":100},"account_ref":{"type":"string","maxLength":128}},"required":[],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},
{"name":"userio.channels.search","description":"Search this user's chats and retained message history by name, text, conversation id or message id. The same core as the web search: scope=conversation returns one row per chat, scope=message returns one row per matching message with a deep link. Read the rows from `structuredContent.results` and pass a found conversation_id to userio.channels.read.","inputSchema":{"type":"object","properties":{"query":{"type":"string","minLength":2,"maxLength":256},"conversation_id":{"type":"string","maxLength":128},"message_id":{"type":"string","maxLength":256},"channel":{"type":"string","enum":["mail","telegram","whatsapp","matrix","vk","sms","chatgpt","max","yandex","dion"]},"scope":{"type":"string","enum":["conversation","message"]},"mode":{"type":"string","enum":["text","semantic","hybrid"]},"match_type":{"type":"string","enum":["all","exact","fuzzy"]},"account_ref":{"type":"string","maxLength":128},"conversation_ids":{"type":"array","items":{"type":"string","maxLength":128},"maxItems":100},"limit":{"type":"integer","minimum":1,"maximum":100},"offset":{"type":"integer","minimum":0},"ignored_chats":{"type":"array","items":{"type":"string"},"maxItems":100}},"required":[],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},
{"name":"userio.workspace.policy.get","description":"Read user-scoped automatic processing defaults and revision.","inputSchema":{"type":"object","properties":{},"required":[],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},
{"name":"userio.workspace.policy.chats.list","description":"Search known chats by account, peer, title, kind, or rule (at most 200 per page).","inputSchema":{"type":"object","properties":{"source":{"type":"string"},"account_ref":{"type":"string"},"peer_id":{"type":"string"},"conversation_kind":{"type":"string","enum":["direct","group","channel","unknown","telegram_bot"]},"action":{"type":"string","enum":["allow","ignore","inherit"]},"query":{"type":"string","maxLength":128},"limit":{"type":"integer","minimum":1,"maximum":200},"offset":{"type":"integer","minimum":0,"maximum":100000}},"required":[],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},
{"name":"userio.workspace.policy.evaluate","description":"Explain the current automatic processing decision for one known chat.","inputSchema":{"type":"object","properties":{"conversation_id":{"type":"string","minLength":1,"maxLength":128}},"required":["conversation_id"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},
{"name":"userio.inbox.list_new","description":"Compatibility alias: list this user's unread messages. Exact stored task-reply matches may include task_reply_association metadata; unresolved replies are never inferred and this metadata grants no send authority.","inputSchema":{"type":"object","properties":{"limit":{"type":"integer","minimum":1,"maximum":100},"channel":{"type":"string","enum":["mail","telegram","whatsapp","matrix","vk","sms","chatgpt","max","yandex","dion"]},"ignored_chats":{"type":"array","items":{"type":"string"},"maxItems":100}},"required":[],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},
{"name":"userio.conversation.get","description":"Compatibility alias: read a conversation. Exact stored task-reply matches may include task_reply_association metadata; unresolved replies are never inferred and this metadata grants no send authority.","inputSchema":{"type":"object","properties":{"conversation_id":{"type":"string"},"ignored_chats":{"type":"array","items":{"type":"string"},"maxItems":100}},"required":["conversation_id"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}},
{"name":"userio.accounts.list","description":"List this user's connected accounts.","inputSchema":{"type":"object","properties":{},"required":[],"additionalProperties":false},"annotations":{"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}}
]"#;

struct CatalogPrincipalObservation {
    restrictions: PrincipalRestrictions,
    direct_owner_verified: bool,
    service_account: bool,
    messenger_grants_present: bool,
}

struct CatalogCapabilityObservation<'a> {
    principal: &'a CatalogPrincipalObservation,
    request: &'a Value,
    read: bool,
}

/// Exact independently observed support for the whole descriptor schema,
/// not just a route name or a subset of its arguments. There is deliberately
/// no production constructor; fixture-only receipts illustrate the boundary.
struct VerifiedHandlerSupport<'a> {
    principal: &'a CatalogPrincipalObservation,
    request: &'a Value,
    descriptors: &'a [Value],
}

struct VerifiedCatalogObservation<'a> {
    request: &'a Value,
    principal: &'a CatalogPrincipalObservation,
    capability: Option<CatalogCapabilityObservation<'a>>,
    support: Option<VerifiedHandlerSupport<'a>>,
}

enum CatalogProjection {
    Unavailable,
    Unsupported,
    // This is a private subset only, NOT a full legacy manifest or a public
    // declaration that the registered native handler set is ready.
    PrivateSubset(Value),
}

fn project_private_read_catalog(
    request: &Value,
    verified: Option<&VerifiedCatalogObservation<'_>>,
) -> CatalogProjection {
    use CatalogProjection::*;
    let Some(verified) = verified else {
        return Unavailable;
    };
    if !std::ptr::eq(request, verified.request) {
        return Unavailable;
    }
    if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || request.get("id").map_or(true, Value::is_null)
        || request.get("method").and_then(Value::as_str) != Some("tools/list")
        || request.get("params").is_some_and(|v| !v.is_object())
    {
        return Unsupported;
    }
    let principal = verified.principal;
    // The full legacy scoped/service manifests require their own grant and
    // link observations. Do not infer direct-owner access from role strings.
    if !principal.direct_owner_verified
        || principal.service_account
        || principal.messenger_grants_present
        || principal.restrictions.messenger_accounts_present
    {
        return Unsupported;
    }
    let Some(capability) = verified.capability.as_ref() else {
        return Unavailable;
    };
    let Some(support) = verified.support.as_ref() else {
        return Unavailable;
    };
    if !std::ptr::eq(principal, capability.principal)
        || !std::ptr::eq(principal, support.principal)
        || !std::ptr::eq(request, capability.request)
        || !std::ptr::eq(request, support.request)
    {
        return Unavailable;
    }
    let Ok(catalog) = serde_json::from_str::<Vec<Value>>(LEGACY_DESCRIPTORS) else {
        return Unavailable;
    };
    let mut supported = BTreeSet::new();
    for descriptor in support.descriptors {
        let Some(name) = descriptor.get("name").and_then(Value::as_str) else {
            return Unavailable;
        };
        if !catalog.iter().any(|known| known == descriptor) || !supported.insert(name) {
            // Unknown, changed, abbreviated or repeated descriptor is not
            // complete support proof. Never advertise an approximation.
            return Unavailable;
        }
    }
    let mut tools = Vec::new();
    for descriptor in catalog {
        let Some(name) = descriptor.get("name").and_then(Value::as_str) else {
            return Unavailable;
        };
        if capability.read
            && supported.contains(name)
            && restrict_mcp_tail(&principal.restrictions, name).is_none()
        {
            tools.push(descriptor);
        }
    }
    PrivateSubset(json!({"tools":tools}))
}

#[cfg(test)]
#[path = "mcp_read_catalog_tests.rs"]
mod tests;

// Private MCP control envelope; shares exact descriptor proof, no public route.
#[path = "mcp_control.rs"]
mod mcp_control;
