//! Actual private source receiver for one existing primary MCP stored read.
//! Only the explicit loopback raw transport, no default/public listener,
//! selected external origin, or handler advertisement.
//! The exact legacy absent-Origin branch does not look up a base URL.
//! A present Origin, possible account-link credential, unknown static
//! registrations, any proxy result, or unsupported principal stays refused.
use super::{NativeReadReply, NativeReadRuntimeHandle};
use crate::{
    auth_startup_config::SelectedAuthStartup,
    configured_auth_match::ProxyRouteEligibility,
    http_credential_dispatch::ObservedHttpCredential,
    owner_read_router::{project_capability_status, validate_preference_schema},
    principal_resolution::{PrincipalOrigin, ResolvedPrincipal},
    private_stored_token::{Scope, StoredGateObservation, VerifiedStoredToken},
    read_process_startup::raw_configured_transport::{
        raw_http_head::{PendingPrimaryMcp, RawRequestHead},
        receive_refusal,
    },
    workspace_chat_policy::ReadCapabilityFact,
    AdmittedOwner, ReadStore,
};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};
use userio_core::{
    mcp_compaction::compact_tool_result,
    primary_mcp_arguments::normalize_tool_call,
    primary_mcp_transport::{observe_frame_without_origin, FrameHeaders},
    RestrictionRefusalObservation, StoredRestrictionScope,
};

const TOOL: &str = "userio.workspace.triage.get";
const MODERN: &str = "2026-07-28";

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

fn direct_personal<'a, 's>(
    resolved: &'a ResolvedPrincipal<ObservedHttpCredential<'s>>,
) -> Result<&'a VerifiedStoredToken<'s>, NativeReadReply> {
    if resolved.origin() != PrincipalOrigin::StoredBearer {
        return Err(unavailable());
    }
    match resolved.principal() {
        ObservedHttpCredential::Stored(receipt)
            if matches!(receipt.metadata().scope(), Scope::PersonalFull) =>
        {
            Ok(receipt)
        }
        _ => Err(unavailable()),
    }
}

fn current_receipts(
    store: &ReadStore,
    outer: &VerifiedStoredToken<'_>,
    inner: &VerifiedStoredToken<'_>,
    now: f64,
) -> Result<(), NativeReadReply> {
    if outer.metadata() != inner.metadata() {
        return Err(forbidden());
    }
    for receipt in [outer, inner] {
        // This rechecks the exact stored token digest, current restrictions
        // and connection pointer. Negative gate completion is required in
        // addition to the prior positive verified PersonalFull match.
        match receipt.observe_mcp_tail_refusal(&store.connection, now, TOOL) {
            Ok(StoredGateObservation::Observed(
                RestrictionRefusalObservation::NoRefusalObserved,
            )) if matches!(receipt.metadata().scope(), Scope::PersonalFull) => (),
            _ => return Err(unavailable()),
        }
    }
    Ok(())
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

fn read_triage_body(
    store: &ReadStore,
    outer: &VerifiedStoredToken<'_>,
    inner: &VerifiedStoredToken<'_>,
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
    let result: Result<(Value, bool), NativeReadReply> = (|| {
        current_receipts(store, outer, inner, current_time()?)?;
        let owner =
            AdmittedOwner::from_admission(inner.metadata().owner_id()).ok_or_else(unavailable)?;
        let read = read_gate(&snapshot, owner.user_id())?;
        let body = if read {
            let settings = store
                .owner_workspace_triage_settings_in_snapshot(
                    &owner,
                    ReadCapabilityFact::Enabled,
                    &snapshot,
                )
                .map_err(|_| unavailable())?;
            json!({"ok":true,"settings":settings})
        } else {
            // Exact legacy required read capability failure, not a settings
            // object. No owner triage SQL executes on this branch.
            json!({"ok":false,"error":"read_capability_disabled"})
        };
        current_receipts(store, outer, inner, current_time()?)?;
        Ok((body, read))
    })();
    snapshot.rollback().map_err(|_| unavailable())?;
    let (body, read) = result?;
    // Refuse a stale token or changed preference observed after rollback
    // before serializing any private data.
    current_receipts(store, outer, inner, current_time()?)?;
    if read_gate(&store.connection, inner.metadata().owner_id())? != read {
        return Err(unavailable());
    }
    current_receipts(store, outer, inner, current_time()?)?;
    Ok(body)
}

fn response(
    request: &Value,
    mut body: Value,
    ignored: &[String],
    compact: bool,
) -> Result<NativeReadReply, NativeReadReply> {
    if !ignored.is_empty() {
        body["warnings"] = json!(ignored
            .iter()
            .map(|name| format!("field {name} is unknown and was ignored; known: "))
            .collect::<Vec<_>>());
    }
    if compact {
        body = compact_tool_result(Some(TOOL), &body).ok_or_else(unavailable)?;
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

impl NativeReadRuntimeHandle {
    pub(in super::super) fn serve_private_primary_mcp_pending(
        &self,
        policy: &SelectedAuthStartup,
        pending: PendingPrimaryMcp<'_>,
    ) -> NativeReadReply {
        match self.finish_private_primary_mcp_pending(policy, pending) {
            Ok(reply) | Err(reply) => reply,
        }
    }

    fn finish_private_primary_mcp_pending(
        &self,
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
        if header(pending.head(), "Accept")
            .is_some_and(|accept| accept.contains("text/event-stream"))
        {
            return Err(unavailable());
        }

        let store = self.service().store();
        let now = current_time()?;
        // Exact legacy primary POST has both outer restricted and inner
        // authenticated principal observations, neither allows proxy.
        let headers: Vec<_> = pending.head().header_pairs().collect();
        let outer = store
            .observe_http_credentials(policy, &headers, now, Some(ProxyRouteEligibility::Denied))
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        let outer = direct_personal(&outer)?;
        let inner = store
            .observe_http_credentials(policy, &headers, now, Some(ProxyRouteEligibility::Denied))
            .map_err(|_| unavailable())?
            .ok_or_else(unavailable)?;
        let inner = direct_personal(&inner)?;
        current_receipts(store, outer, inner, now)?;
        // Both actual direct stored PersonalFull receipts must match before
        // waiting for the remainder of the same single-use TCP body.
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
        if request.pointer("/params/name").and_then(Value::as_str) != Some(TOOL) {
            return Err(forbidden());
        }
        // Immutable exact framed request and actual verified PersonalFull
        // receipt supply the schema and fixed read scope. No owner in args.
        let (arguments, ignored) =
            normalize_tool_call(&request, StoredRestrictionScope::PersonalFull)
                .map_err(|_| invalid_frame())?;
        if arguments.as_object().is_none_or(|args| !args.is_empty()) {
            return Err(forbidden());
        }
        if !inbound.proves_no_inbound_match_for(policy) {
            return Err(unavailable());
        }
        let body = read_triage_body(store, outer, inner)?;
        let compact = header(head, "Sec-Fetch-Site") != Some("same-origin");
        response(&request, body, &ignored, compact)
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
