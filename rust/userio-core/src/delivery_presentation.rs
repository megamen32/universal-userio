//! Read-only presentation of an existing stored receipt. No send or retry authority.
use serde_json::{json, Value};

fn python_space(c: char) -> bool {
    c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c)
}

fn optional_text(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}

pub fn fields(raw: &str) -> Value {
    let receipt = raw.trim_matches(python_space);
    let (status, confirmed, message, idempotency, sent_copy) = if receipt.is_empty() {
        ("unknown", false, None, None, json!({}))
    } else if receipt.starts_with("scheduled:") {
        let message = receipt.rsplit(':').next().unwrap_or("");
        ("scheduled", false, optional_text(message), None, json!({}))
    } else if receipt.starts_with("himalaya:") {
        let mut parts = receipt.split(':');
        let message = parts.nth(3).unwrap_or("");
        let copy_state = parts.next().unwrap_or("");
        let (saved, reason) = match copy_state {
            "saved" => ("true", ""),
            "not_saved_command_failed" => ("false", "sent_copy_command_failed"),
            "not_saved_rejected" => ("false", "sent_copy_rejected"),
            _ => ("", ""),
        };
        ("smtp_accepted", false, optional_text(message), optional_text(message),
            json!({"saved":saved,"mailbox":"sent","reason":reason}))
    } else {
        // The historical opaque provider receipt preserves its existing meaning.
        // No provider message id can be manufactured from an opaque string.
        ("delivered", true, None, None, json!({}))
    };
    json!({"sent":confirmed,"delivery_status":status,"delivery_confirmed":confirmed,
        "delivery_unconfirmed":status == "smtp_accepted","message_id":message,
        "idempotency_key":idempotency,"sent_copy":sent_copy})
}
