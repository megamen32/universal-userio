//! Pure projection of the registered Telegram contact.resolve result.
//! The enclosing runtime selects and authorizes the exact connector/account;
//! this command cannot discover accounts, execute lookups, or admit messages.
use serde_json::{json, Value};

fn username_valid(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && value.bytes().any(|byte| byte.is_ascii_alphabetic())
}

fn direct_peer(value: &str) -> bool {
    let bytes = value.as_bytes();
    (1..=19).contains(&bytes.len())
        && bytes.first().is_some_and(|byte| (b'1'..=b'9').contains(byte))
        && bytes.iter().all(u8::is_ascii_digit)
}

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["account_ref", "requested_username", "result"]) {
        return Err("invalid_request");
    }
    let (Some(account), Some(requested)) = (
        input["account_ref"].as_str(),
        input["requested_username"].as_str(),
    ) else {
        return Err("invalid_request");
    };
    if account.is_empty() || !username_valid(requested) {
        return Err("invalid_request");
    }
    let invalid = || json!({"valid":false});
    let Some(result) = input["result"].as_object() else {
        return Ok(invalid());
    };
    let (Some(peer), Some(username)) = (
        result.get("peer_id").and_then(Value::as_str),
        result.get("username").and_then(Value::as_str),
    ) else {
        return Ok(invalid());
    };
    if !direct_peer(peer)
        || !username_valid(username)
        || !username.eq_ignore_ascii_case(requested)
        || ["account_ref", "account_id"].iter().any(|key| {
            result.get(*key).is_some_and(|value| value.as_str() != Some(account))
        })
    {
        return Ok(invalid());
    }
    let name = match result.get("name") {
        None | Some(Value::Null) => "",
        Some(Value::String(name)) => name.trim_matches(|ch: char| {
            // Python's str.strip also strips these four control separators.
            ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch)
        }),
        _ => return Ok(invalid()),
    };
    let display_name = if name.is_empty() {
        format!("@{username}")
    } else {
        name.to_owned()
    };
    // Return only the direct contact identity and display fields. Provider
    // credentials, phone and other incidental result metadata are not projected.
    Ok(json!({"valid":true,"peer_id":peer,"username":username,"display_name":display_name}))
}
