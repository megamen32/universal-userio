//! Private standalone PATCH request/envelope glue, compiled only within the
//! existing disposable draft-edit test module. No public router, owner grant,
//! production connection, actual write, provider, send or body disclosure
//! beyond the legacy successful edit response. Existing effect owns only a
//! fresh fictional isolated SQLite fixture.
use super::{AdmittedDraftEdit, DraftEditEffect, DraftEditEffectError};
use crate::{
    draft_expiry_effect::AdmittedDraftExpiry,
    owner_read_router::OwnerGetReply,
    private_read_target::{parse_read_target, ReadTargetError},
};
use serde_json::{json, Value};
use userio_core::draft_edit_transition::{prepare_draft_edit_body, DraftEditError};

const PREFIX: &str = "/v1/drafts/";
const EDIT_UNCONFIRMED: &str = "Не удалось подтвердить изменение. Обновите диалог перед повтором.";

struct VerifiedDraftPatch<'a, 'r> {
    admitted: AdmittedDraftEdit<'a>,
    method: &'r str,
    raw_target: &'r str,
}
enum Payload<'a> {
    // Existing transport parsed JSON value. This module does not read a body
    // stream or assert that an arbitrary parsed object belongs to a request.
    Decoded(&'a Value),
    InvalidJson,
    Unavailable,
}
struct BoundPayload<'g, 'a, 'r> {
    request: &'g VerifiedDraftPatch<'a, 'r>,
    payload: Payload<'g>,
}
struct BoundExpiry<'g, 'a, 'r> {
    request: &'g VerifiedDraftPatch<'a, 'r>,
    expiry: &'g AdmittedDraftExpiry<'a>,
}

fn error(status: u16, reason: &str) -> OwnerGetReply {
    OwnerGetReply::Handled {
        status,
        body: json!({"error":reason}),
    }
}

fn body_text(payload: &Value) -> Result<String, OwnerGetReply> {
    let obj = payload
        .as_object()
        .ok_or_else(|| error(400, "JSON object required"))?;
    // Legacy str(payload.get("body") or ""). Exact supported text, falsey
    // values, boolean true and bounded integral JSON scalars; do not silently
    // substitute JSON stringification for Python repr of truthy containers or
    // float formatting. Those remain explicit unsupported inputs.
    match obj.get("body") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok(String::new()),
        Some(Value::String(body)) => Ok(body.clone()),
        Some(Value::Bool(true)) => Ok("True".to_owned()),
        Some(Value::Number(n)) if n.as_f64() == Some(0.0) => Ok(String::new()),
        Some(Value::Number(n)) if n.is_i64() || n.is_u64() => Ok(n.to_string()),
        Some(Value::Array(v)) if v.is_empty() => Ok(String::new()),
        Some(Value::Object(v)) if v.is_empty() => Ok(String::new()),
        _ => Err(error(400, "unsupported draft body type")),
    }
}

fn compose_draft_patch(
    effect: &mut DraftEditEffect<'_>,
    method: &str,
    raw_target: &str,
    verified: Option<&VerifiedDraftPatch<'_, '_>>,
    payload: Option<&BoundPayload<'_, '_, '_>>,
    expiry: Option<&BoundExpiry<'_, '_, '_>>,
    now: f64,
) -> OwnerGetReply {
    if method != "PATCH" {
        return error(405, "method not allowed");
    }
    let Some(verified) = verified else {
        return error(503, "draft edit unavailable");
    };
    if verified.method != method || verified.raw_target != raw_target {
        return error(403, "forbidden");
    }
    let parsed = match parse_read_target(raw_target) {
        Ok(parsed) => parsed,
        Err(ReadTargetError::InvalidTarget) => return error(400, "invalid request target"),
        Err(ReadTargetError::TooLong) => return error(414, "request target too long"),
    };
    let Some(raw_id) = parsed.path.strip_prefix(PREFIX) else {
        return error(404, "not found");
    };
    // Legacy draft PATCH does NOT unquote this path ID (unlike other
    // message/history routes). Outer slashes only; query ignored.
    let id = raw_id.trim_matches('/');
    if id != verified.admitted.draft_id {
        return error(403, "forbidden");
    }
    let Some(payload) = payload else {
        return error(503, "draft edit unavailable");
    };
    if !std::ptr::eq(payload.request, verified) {
        return error(403, "forbidden");
    }
    let body = match &payload.payload {
        Payload::Decoded(value) => match body_text(value) {
            Ok(text) => text,
            Err(reply) => return reply,
        },
        Payload::InvalidJson => return error(400, "invalid JSON"),
        Payload::Unavailable => return error(503, "draft edit unavailable"),
    };
    // The existing route rejects blank ID/body before the expiry operation.
    // Reuse the same core Python-compatible trim check as the store effect.
    if id.is_empty() || prepare_draft_edit_body(&body).is_err() {
        return error(400, "draft id and body are required");
    }
    let Some(expiry) = expiry else {
        return error(503, "draft expiry unavailable");
    };
    if !std::ptr::eq(expiry.request, verified) {
        return error(403, "forbidden");
    }
    match effect.apply(&verified.admitted, Some(expiry.expiry), &body, now) {
        Ok(draft) => OwnerGetReply::Handled {
            status: 200,
            body: json!({
                "id":draft.id,"status":draft.status,"body":draft.body
            }),
        },
        Err(DraftEditEffectError::Plan(DraftEditError::DraftNotFound)) => {
            error(404, "'draft not found'")
        }
        Err(DraftEditEffectError::Plan(kind)) => error(400, kind.message()),
        Err(DraftEditEffectError::MissingExpiryScope) => error(503, "draft expiry unavailable"),
        Err(DraftEditEffectError::ExpiryScopeMismatch) => error(403, "forbidden"),
        Err(DraftEditEffectError::NotIsolatedMemory) => error(503, "draft edit unavailable"),
        // A storage/expiry/commit failure is not success; the legacy catch
        // supplies a confirmation-failure response for RuntimeError/OSError.
        // Uncaught SQLite IntegrityError has no stable legacy HTTP response;
        // fail closed here rather than manufacture an edited draft.
        Err(_) => error(502, EDIT_UNCONFIRMED),
    }
}

#[cfg(test)]
#[path = "draft_edit_patch_tests.rs"]
mod tests;
