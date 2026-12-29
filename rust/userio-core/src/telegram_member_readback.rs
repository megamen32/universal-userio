//! Pure proof of exact desired member state from the existing QR receipt.
use crate::command::keys;
use serde_json::{json, Value};

fn positive(id: &str) -> bool {
    id.as_bytes().first().is_some_and(|b| (b'1'..=b'9').contains(b))
        && id.bytes().all(|b| b.is_ascii_digit())
}

fn verified(input: &Value) -> Option<bool> {
    let operation = input["operation"].as_str()?;
    let peer = input["peer_id"].as_str()?;
    let participant = input["participant_id"].as_str()?;
    let ban = input["ban_on_supergroup"].as_bool()?;
    let result = &input["result"];
    if !matches!(operation, "group_invite" | "group_remove")
        || !peer.strip_prefix('-').is_some_and(positive)
        || !positive(participant)
        || result["status"] != "complete"
        || result["readback_verified"].as_bool() != Some(true)
        || result["peer_id"].as_str() != Some(peer)
        || result["participant_id"].as_str() != Some(participant)
    {
        return Some(false);
    }
    let kind = &input["conversation_kind"];
    if kind.is_null() {
        // The historical invite envelope can omit kind, never infer a ban.
        let observed = &result["conversation_kind"];
        return Some(operation == "group_invite"
            && (observed.is_null() || matches!(observed.as_str(), Some("group" | "channel")))
            && result["effect"].is_null());
    }
    let kind = kind.as_str()?;
    if !matches!(kind, "group" | "channel") || result["conversation_kind"].as_str() != Some(kind) {
        return Some(false);
    }
    Some(if operation == "group_remove" && kind == "channel" {
        ban && result["effect"] == "ban"
    } else {
        result["effect"].is_null()
    })
}

pub(crate) fn evaluate(input: &Value) -> Option<Value> {
    if !keys(input, &["operation", "peer_id", "participant_id", "conversation_kind", "ban_on_supergroup", "result"]) {
        return None;
    }
    Some(json!({"valid":verified(input).unwrap_or(false)}))
}
