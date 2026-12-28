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
