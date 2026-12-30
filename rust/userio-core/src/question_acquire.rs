//! Pure durable question availability and completion decisions. No identities, references,
//! receipt material, time, lease operations, or authorization.
use serde_json::{json, Value};

fn terminal_ready(delivery: Option<&str>, has_receipt: bool, has_result: bool) -> bool {
    matches!(delivery, Some("sent" | "failed")) && has_receipt && has_result
}

fn blocker(
    state: Option<&str>,
    delivery: Option<&str>,
    has_receipt: bool,
    has_result: bool,
) -> Option<&'static str> {
    if matches!(state, Some("completed" | "paused" | "handoff" | "transferring")) {
        Some("question_unavailable")
    } else if matches!(delivery, Some("in_flight" | "unknown")) {
        Some("delivery_receipt_must_be_reconciled")
    } else if matches!(delivery, Some("sent" | "failed")) && !terminal_ready(delivery, has_receipt, has_result) {
        Some("terminal_delivery_receipt_incomplete")
    } else {
        None
    }
}

pub(crate) fn evaluate(input: &Value) -> Option<Value> {
    if !crate::command::keys(input, &["state", "delivery_state", "has_receipt", "has_result"]) {
        return None;
    }
    let string_or_null = |value: &Value| value.is_null() || value.is_string();
    if !string_or_null(&input["state"]) || !string_or_null(&input["delivery_state"]) {
        return None;
    }
    let result = blocker(
        input["state"].as_str(),
        input["delivery_state"].as_str(),
        input["has_receipt"].as_bool()?,
        input["has_result"].as_bool()?,
    );
    Some(json!({"blocker":result}))
}

pub(crate) fn evaluate_completion(input: &Value) -> Option<Value> {
    if !crate::command::keys(input, &["delivery_state", "has_receipt", "has_result"]) {
        return None;
    }
    if !input["delivery_state"].is_null() && !input["delivery_state"].is_string() {
        return None;
    }
    let ready = terminal_ready(
        input["delivery_state"].as_str(),
        input["has_receipt"].as_bool()?,
        input["has_result"].as_bool()?,
    );
    Some(json!({"ready":ready}))
}
