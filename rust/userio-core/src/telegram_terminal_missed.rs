//! Exact readback of an existing Telegram terminal discard receipt.
//! The caller supplies its existing UUIDv5 identity; no authority, IO or dial.
use serde_json::{json, Value};

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["identity", "record"]) {
        return Err("invalid_request");
    }
    let Some(identity) = input["identity"].as_str() else {
        return Err("invalid_request");
    };
    Ok(json!({"valid": valid(identity, &input["record"])}))
}

fn positive_long(s: &str) -> bool {
    !s.starts_with('0')
        && s.len() <= 19
        && !s.is_empty()
        && s.bytes().all(|b| b.is_ascii_digit())
        && s.parse::<i64>().is_ok_and(|n| n > 0)
}

fn valid(identity: &str, record: &Value) -> bool {
    if record["call_id"].as_str() != Some(identity)
        || record["admission_id"].as_str() != Some(identity)
        || record["status"].as_str() != Some("unanswered")
        || record["answered"].as_bool() != Some(false)
        || !matches!(record["relay_status"].as_str(), Some("ACCEPTED" | "CLOSED"))
        || matches!(
            record["relay_reconciliation"].as_str(),
            Some("pending" | "unavailable")
        )
        || !(record["relay_reconciliation"].is_null() || record["relay_reconciliation"].is_string())
    {
        return false;
    }
    let (
        Some(owner),
        Some(request),
        Some(account),
        Some(recipient),
        Some(generation),
        Some(provider),
        Some(rpc),
    ) = (
        record["owner_user_id"].as_str(),
        record["request_id"].as_str(),
        record["account_ref"].as_str(),
        record["target"].as_str(),
        record["store_generation"].as_str(),
        record["provider_call_id"].as_str(),
        record["relay_discard_request_id"].as_str(),
    )
    else {
        return false;
    };
    if generation.len() != 32
        || !generation
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || !positive_long(provider)
        || !rpc
            .strip_prefix("rpc-")
            .is_some_and(|s| (8..=19).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    record["relay_terminal_missed"]
        == json!({
            "receipt_type":"telegram-relay-discard-fenced-v1","admission_id":identity,
            "account_id":account,"recipient_id":recipient,"call_id":provider,
            "request_id":rpc,"discarded":true,"owner_user_id":owner,
            "noticeplace_request_id":request,"store_generation":generation
        })
}
