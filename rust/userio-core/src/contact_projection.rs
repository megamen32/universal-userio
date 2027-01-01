//! Pure projection of the registered Telegram contact.resolve result.
//! The enclosing runtime selects and authorizes the exact connector/account;
//! this command cannot discover accounts, execute lookups, or admit messages.
use serde_json::{json, Value};
use std::borrow::Cow;

fn username_valid(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && value.bytes().any(|byte| byte.is_ascii_alphabetic())
}

fn direct_peer(value: &str) -> bool {
    let bytes = value.as_bytes();
    (1..=19).contains(&bytes.len())
        && bytes
            .first()
            .is_some_and(|byte| (b'1'..=b'9').contains(byte))
        && bytes.iter().all(u8::is_ascii_digit)
}

/// Transport-independent fields of the already scoped provider result.
/// A bridge must validate its wire/object graph before extracting these fields.
pub struct ContactFields<'a> {
    pub peer: Option<&'a str>,
    pub username: Option<&'a str>,
    pub name: Option<Option<&'a str>>,
    pub account_matches: bool,
}

pub struct ContactProjection<'a> {
    pub peer: &'a str,
    pub username: &'a str,
    pub display_name: Cow<'a, str>,
}

/// The one pure contact transformation shared by JSON and typed local bridges.
pub fn project<'a>(
    account: &str,
    requested: &str,
    result: Option<ContactFields<'a>>,
) -> Result<Option<ContactProjection<'a>>, &'static str> {
    if account.is_empty() || !username_valid(requested) {
        return Err("invalid_request");
    }
    let Some(result) = result else {
        return Ok(None);
    };
    let (Some(peer), Some(username), Some(name)) = (result.peer, result.username, result.name)
    else {
        return Ok(None);
    };
    if !direct_peer(peer)
        || !username_valid(username)
        || !username.eq_ignore_ascii_case(requested)
        || !result.account_matches
    {
        return Ok(None);
    }
    let name = name.unwrap_or("").trim_matches(|ch: char| {
        // Python's str.strip also strips these four control separators.
        ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch)
    });
    let display_name = if name.is_empty() {
        Cow::Owned(format!("@{username}"))
    } else {
        Cow::Borrowed(name)
    };
    Ok(Some(ContactProjection {
        peer,
        username,
        display_name,
    }))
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
    let fields = input["result"].as_object().map(|result| ContactFields {
        peer: result.get("peer_id").and_then(Value::as_str),
        username: result.get("username").and_then(Value::as_str),
        name: match result.get("name") {
            None | Some(Value::Null) => Some(None),
            Some(Value::String(name)) => Some(Some(name.as_str())),
            _ => None,
        },
        account_matches: !["account_ref", "account_id"].iter().any(|key| {
            result
                .get(*key)
                .is_some_and(|value| value.as_str() != Some(account))
        }),
    });
    // Return only direct contact identity/display fields, never incidental metadata.
    Ok(match project(account, requested, fields)? {
        None => json!({"valid":false}),
        Some(value) => json!({"valid":true,"peer_id":value.peer,"username":value.username,
                              "display_name":value.display_name.as_ref()}),
    })
}
