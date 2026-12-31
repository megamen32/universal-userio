//! Receipt classification only; account, bearer and GET effects remain in the
//! existing scoped provider caller. No negative delivery proof or replay.
use serde_json::{json, Value};

fn digest(value: &Value) -> Option<&str> {
    let text = value.as_str()?;
    (text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then_some(text)
}

fn matches(input: &Value, observed: &str, expected: &str) -> bool {
    digest(&input[expected]).is_some_and(|value| digest(&input[observed]) == Some(value))
}

fn event_id(value: &Value) -> Option<&str> {
    let text = value.as_str()?;
    (text.len() <= 1024
        && text.starts_with('$')
        && text.bytes().all(|b| (b'!'..=b'~').contains(&b)))
    .then_some(text)
}

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(
        input,
        &[
            "event_type",
            "msgtype",
            "sender_matches",
            "room_matches",
            "body_sha256",
            "expected_body_sha256",
            "transaction_sha256",
            "expected_transaction_sha256",
            "relation_absent",
            "event_id",
        ],
    ) {
        return Err("invalid_request");
    }
    let id = if input["event_type"].as_str() == Some("m.room.message")
        && input["msgtype"].as_str() == Some("m.text")
        && input["sender_matches"].as_bool() == Some(true)
        && input["room_matches"].as_bool() == Some(true)
        && input["relation_absent"].as_bool() == Some(true)
        && matches(input, "body_sha256", "expected_body_sha256")
        && matches(input, "transaction_sha256", "expected_transaction_sha256")
    {
        event_id(&input["event_id"])
    } else {
        None
    };
    Ok(json!({"event_id":id}))
}
