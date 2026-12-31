//! Pure positive classification of an existing WhatsApp QR send journal
//! observation. The authorized caller retains the original durable claim,
//! owner/account/peer/attempt correlation, provider read and state updates.
//! No new send, replay, non-submission verdict, credential or authority.
use serde_json::{json, Value};

fn digest(value: &Value) -> Option<&str> {
    let text = value.as_str()?;
    (text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then_some(text)
}

fn message_id(value: &Value) -> Option<&str> {
    let text = value.as_str()?;
    ((8..=128).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    .then_some(text)
}

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(
        input,
        &[
            "state",
            "expected_body_sha256",
            "observed_body_sha256",
            "reply_absent",
            "message_id",
        ],
    ) {
        return Err("invalid_request");
    }
    let body_matches = digest(&input["expected_body_sha256"])
        .is_some_and(|expected| digest(&input["observed_body_sha256"]) == Some(expected));
    let identity = if input["state"].as_str() == Some("sent")
        && body_matches
        && input["reply_absent"].as_bool() == Some(true)
    {
        message_id(&input["message_id"])
    } else {
        None
    };
    Ok(json!({"message_id": identity}))
}
