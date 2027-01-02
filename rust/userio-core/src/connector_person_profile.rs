//! Pure shape of the existing registered profile readback used when opening
//! a previously unseen person conversation. Registry selection, account-wide
//! grant, provider operation and conversation persistence remain with caller.
use serde_json::{json, Value};

fn target(value: &Value) -> Option<&str> {
    let peer = value.as_str()?;
    (peer.len() <= 19
        && peer
            .as_bytes()
            .first()
            .is_some_and(|b| (b'1'..=b'9').contains(b))
        && peer.bytes().all(|b| b.is_ascii_digit()))
    .then_some(peer)
}

fn matches_id(value: &Value, peer: &str) -> bool {
    if let Some(id) = value.as_str() {
        return id == peer;
    }
    // serde_json distinguishes unsigned/integer numbers from float and bool.
    value.as_u64().is_some_and(|id| id.to_string() == peer)
}

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["peer_ref", "profile_kind", "profile_id"]) {
        return Err("invalid_request");
    }
    let valid = target(&input["peer_ref"]).is_some_and(|peer| {
        input["profile_kind"].as_str() == Some("user") && matches_id(&input["profile_id"], peer)
    });
    Ok(json!({"valid": valid}))
}
