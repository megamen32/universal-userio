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

/// Existing literal contact branches do not perform provider lookup or send.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiteralContactError {
    PhoneRequired,
    MatrixRoomRequired,
    UnsupportedProvider,
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

/// Project the already selected enabled owner account's literal address only.
pub fn project_literal_contact(
    provider: &str,
    account_ref: &str,
    identifier: &str,
) -> Result<Value, LiteralContactError> {
    use LiteralContactError::*;
    let identifier = identifier.trim_matches(python_space);
    let provider = provider.trim_matches(python_space).to_ascii_lowercase();
    let (source, peer, route, kind) = match provider.as_str() {
        "sms" | "whatsapp" => {
            use unicode_general_category::{get_general_category, GeneralCategory};
            // Python r"[^\d]" keeps Unicode decimal digits; its following
            // ASCII phone regex rejects non-ASCII and out-of-range lengths.
            let digits: String = identifier
                .chars()
                .filter(|c| get_general_category(*c) == GeneralCategory::DecimalNumber)
                .collect();
            if !(7..=15).contains(&digits.len()) || !digits.bytes().all(|c| c.is_ascii_digit()) {
                return Err(PhoneRequired);
            }
            if provider == "sms" {
                let address = crate::sms_native_history::sms_address(&format!("+{digits}"))
                    .map_err(|_| PhoneRequired)?;
                ("sms", address, "sms", "direct")
            } else {
                ("whatsapp", digits, "whatsapp-reply", "direct")
            }
        }
        "matrix" => {
            let Some((local, host)) = identifier.strip_prefix('!').and_then(|v| v.split_once(':'))
            else {
                return Err(MatrixRoomRequired);
            };
            if local.is_empty()
                || host.is_empty()
                || local.chars().any(python_space)
                || host.chars().any(|c| python_space(c) || c == '/')
            {
                return Err(MatrixRoomRequired);
            }
            (
                account_ref,
                identifier.to_owned(),
                "matrix-read-only",
                "group",
            )
        }
        _ => return Err(UnsupportedProvider),
    };
    Ok(
        json!({"provider":provider,"account_ref":account_ref,"channel":source,
        "peer_id":peer,"display_name":peer,"route_id":route,"peer_kind":kind,"identifier":identifier}),
    )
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
