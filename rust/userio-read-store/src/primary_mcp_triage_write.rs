//! Actual primary MCP triage-setting admission in the selected read runtime.
//! Normalization, exact authentic principal and current legacy send refusal
//! precede the explicit missing-writer boundary. No AdmittedOwner for
//! mutation, writable SQLite handle, transaction or operation grant is made.
use super::{
    current_time, invalid_frame, principal::PrimaryPrincipalPair, tool_response, unavailable,
    NativeReadReply,
};
use crate::{
    owner_read_router::{project_capability_status, validate_preference_schema},
    ReadStore,
};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Map, Number, Value};

const TOOL: &str = "userio.workspace.triage.set";

pub(super) fn is_triage_set(request: &Value) -> bool {
    request.get("method").and_then(Value::as_str) == Some("tools/call")
        && request.pointer("/params/name").and_then(Value::as_str) == Some(TOOL)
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

fn send_gate(db: &Connection, owner: &str) -> Result<bool, NativeReadReply> {
    validate_preference_schema(db).map_err(|_| unavailable())?;
    let value: Option<String> = db
        .query_row(
            include_str!("owner_send_preference_value.sql"),
            [owner],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| unavailable())?;
    Ok(project_capability_status(value.as_deref()))
}

pub(super) fn serve_triage_set_without_writer(
    store: &ReadStore,
    pair: &PrimaryPrincipalPair<'_, '_>,
    request: &Value,
    authorization: &str,
    compact: bool,
) -> Result<NativeReadReply, NativeReadReply> {
    if !is_triage_set(request) {
        return Err(invalid_frame());
    }
    let _normalized_patch = normalize_patch(request)?;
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
        let owner = pair.current_triage_write_owner(store, current_time()?)?;
        let send = send_gate(&snapshot, &owner)?;
        if pair.current_triage_write_owner(store, current_time()?)? != owner {
            return Err(unavailable());
        }
        Ok((owner, send))
    })();
    snapshot.rollback().map_err(|_| unavailable())?;
    let (owner, send) = observed?;
    if pair.current_triage_write_owner(store, current_time()?)? != owner
        || send_gate(&store.connection, &owner)? != send
        || pair.current_triage_write_owner(store, current_time()?)? != owner
    {
        return Err(unavailable());
    }
    if !send {
        return tool_response(
            request,
            TOOL,
            "enabled, threshold, min_confidence",
            json!({"ok":false,"error":"send_capability_disabled"}),
            &[],
            compact,
        );
    }
    // A positive read-side send observation is not writable authority.
    // The existing apply_triage_settings effect needs the activated
    // same-open writable connection, an operation-bound writable owner
    // admission and its exact observed triage row; the PrivateDeploymentPathWriter
    // is still preflight-only and cannot provide that receipt. The selected
    // NativeReadRuntimeHandle owns only this read store. No fallback open,
    // fabricated grant, effect call or success/ready signal.
    Ok(NativeReadReply {
        status: 503,
        body: json!({"error":"primary MCP writer unavailable"}),
    })
}
