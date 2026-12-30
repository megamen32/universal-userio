//! The existing provider-neutral ConnectorRegistry read-result contract.
//!
//! Port of the shape checks in src/universal_userio/connector_contract.py
//! read() and history(). Ownership projection, routing, authorization and
//! provider I/O are separate caller responsibilities. A successful stored
//! read never implies live history freshness or provider read acknowledgement.
use serde_json::Value;

/// One exact result arm (chat or message), with an object body.
pub fn read_one(target: &Value, result: &Value) -> bool {
    let Some(target) = target.as_object() else { return false };
    let key = if target.contains_key("chat_id") { "chat" } else { "message" };
    result.as_object().is_some_and(|object| {
        object.len() == 1 && object.get(key).is_some_and(Value::is_object)
    })
}

/// Existing stored-history response shape, not live provider history.
/// The reference caller has already checked the typed request and scope.
pub fn stored_history(account_ref: &str, target: &Value, result: &Value) -> bool {
    let Some(conversation_id) = target["conversation_id"].as_str() else { return false };
    let Some(limit) = target["limit"].as_u64() else { return false };
    let Some(messages) = result["messages"].as_array() else { return false };
    let Some(cursor) = result["next_cursor"].as_str() else { return false };
    result["schema"] == "userio.messenger.v1"
        && result["account_ref"] == account_ref
        && result["conversation_id"] == conversation_id
        && (messages.len() as u64) <= limit
        && messages.iter().all(Value::is_object)
        // Python len(str) counts Unicode code points, not UTF-8 bytes.
        && cursor.chars().count() <= 1024
        && result["mode"] == "stored"
        && result["fresh"] == Value::Bool(false)
        && result["partial"].is_boolean()
        && result["more_stored"].is_boolean()
        && result.get("provider_read_acknowledged").is_none_or(|v| v == &Value::Bool(false))
}

/// Every identity in one live page must be distinct, including native IDs
/// which may have more than one accepted persisted spelling (legacy aliases).
/// The caller retains account/peer binding, native-ID normalization and import.
pub fn unique_live_history_ids(identities: &Value) -> bool {
    let Some(rows) = identities.as_array() else { return false; };
    let mut local = std::collections::BTreeSet::new();
    let mut native = std::collections::BTreeSet::new();
    for row in rows {
        let Some(pair) = row.as_array().filter(|pair| pair.len() == 2) else { return false; };
        let (Some(mid), Some(pid)) = (pair[0].as_str(), pair[1].as_str()) else { return false; };
        if mid.is_empty() || mid.chars().count() > 512
            || pid.is_empty() || pid.chars().count() > 256
            || !local.insert(mid) || !native.insert(pid)
        {
            return false;
        }
    }
    true
}

/// Select newest-first indices within one bounded batch of already parsed
/// collection result objects. The caller retains each original JSON payload;
/// only task identifiers participate in the pure page decision.
pub fn collect_result_page(input: &Value) -> Option<Value> {
    if !crate::command::keys(input, &["task_ids", "task_id", "limit"]) {
        return None;
    }
    let ids = input["task_ids"].as_array()?;
    let limit = usize::try_from(input["limit"].as_u64()?).ok()?;
    if ids.len() > 256 || !(1..=500).contains(&limit) {
        return None;
    }
    let filter = if input["task_id"].is_null() {
        None
    } else {
        Some(input["task_id"].as_str()?)
    };
    if ids.iter().any(|id| !id.is_null() && !id.is_string()) {
        return None;
    }
    let indices: Vec<usize> = ids.iter().enumerate()
        .filter(|(_, id)| filter.is_none_or(|task_id| id.as_str() == Some(task_id)))
        .take(limit).map(|(index, _)| index).collect();
    Some(serde_json::json!({"indices": indices}))
}

/// A dispatched read's documented v1 error classification. This never grants
/// authority, changes discovery, or authorizes a provider retry/effect.
pub fn normalize_read_error(code: &Value, effect: &Value) -> (&'static str, &'static str) {
    let code = match code.as_str() {
        Some("unsupported_operation") => "unsupported_operation",
        Some("invalid_request") => "invalid_request",
        Some("forbidden") => "forbidden",
        Some("not_found") => "not_found",
        Some("unavailable") => "unavailable",
        _ => "unknown",
    };
    let no_effect = effect.as_str() == Some("none")
        && matches!(code, "unsupported_operation" | "invalid_request" | "forbidden" | "not_found");
    (code, if no_effect { "none" } else { "unknown" })
}

fn snippet(preview: &str) -> String {
    preview.chars().take(500).collect()
}

/// Stored list presentation differs from ChatGPT's boolean/zero unread
/// contract. The caller has already chosen the lexical title and retains all
/// row identity, channel mapping and scope decisions outside this projection.
pub fn project_stored_chat_fields(input: &Value) -> Option<Value> {
    if !crate::command::keys(input, &["title", "preview", "unread"]) {
        return None;
    }
    let title = input["title"].as_str()?;
    let preview = input["preview"].as_str()?;
    let unread = input["unread"].as_i64()?;
    Some(serde_json::json!({"title":title,"last_message_snippet":snippet(preview),"unread":unread}))
}

/// Project a read-only chat list summary from adapter-provided lexical fields.
/// Opaque IDs are never coerced from other JSON types or assigned by the core.
pub fn project_chat_summary(input: &Value) -> Option<Value> {
    let id = input["id"].as_str().filter(|id| !id.is_empty())?;
    let channel = input["channel"].as_str().filter(|channel| !channel.is_empty())?;
    let title = input["title"].as_str()?;
    let preview = input["preview"].as_str()?;
    let unread = &input["unread"];
    if !unread.is_boolean() && unread.as_u64() != Some(0) {
        return None;
    }
    Some(serde_json::json!({"id":id,"channel":channel,"title":title,
         "last_message_snippet":snippet(preview),"unread":unread}))
}
