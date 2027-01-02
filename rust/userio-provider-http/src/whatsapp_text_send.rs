//! One fixed QR bridge original draft POST for the existing admitted caller.
//! No route selection, login, owner acquisition, generic requests or replay.
//! An uncertain response requires the existing original-journal readback.
use serde_json::{json, Value};
use std::{io::Read, time::Duration};

const MAX_RECEIPT_BYTES: u64 = 65_536;

#[derive(Debug, PartialEq, Eq)]
pub enum TextSendError {
    Configuration,
    Transport,
    Status(u16),
    Response,
    Scope,
}

struct FixedSend<'a> {
    endpoint: String,
    token: &'a str,
    timeout: Duration,
    payload: String,
}

fn journal_identity(value: &str) -> bool {
    !value.is_empty() && value.encode_utf16().count() < 512
}

fn prepare<'a>(
    base: &str,
    token: &'a str,
    timeout: Duration,
    scope: [&str; 4],
    text: &str,
) -> Result<FixedSend<'a>, TextSendError> {
    let base = crate::http_endpoint_shape::registry_endpoint_shape(base)
        .ok_or(TextSendError::Configuration)?;
    if timeout.is_zero()
        || token.is_empty()
        || token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
        || !scope.iter().all(|value| journal_identity(value))
        || scope[0] != scope[0].trim()
        || text.trim().is_empty()
    {
        return Err(TextSendError::Configuration);
    }
    Ok(FixedSend {
        endpoint: format!("{base}/send"),
        token,
        timeout,
        payload: json!({
            "chatId":scope[0], "message":text, "user_id":scope[1],
            "account_ref":scope[2], "attempt_id":scope[3],
        })
        .to_string(),
    })
}

fn decode(status: u16, reader: impl Read, chat: &str) -> Result<String, TextSendError> {
    if !(200..300).contains(&status) {
        return Err(TextSendError::Status(status));
    }
    let mut raw = Vec::new();
    reader
        .take(MAX_RECEIPT_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|_| TextSendError::Response)?;
    if raw.len() as u64 > MAX_RECEIPT_BYTES {
        return Err(TextSendError::Response);
    }
    let value: Value = serde_json::from_slice(&raw).map_err(|_| TextSendError::Response)?;
    if value["ok"].as_bool() != Some(true) || value["chat_id"].as_str() != Some(chat) {
        return Err(TextSendError::Scope);
    }
    let id = value["messageId"]
        .as_str()
        .filter(|id| {
            (8..=128).contains(&id.len())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        })
        .ok_or(TextSendError::Response)?;
    if let Some(ids) = value.get("messageIds") {
        if ids
            .as_array()
            .is_none_or(|ids| ids.len() != 1 || ids[0].as_str() != Some(id))
        {
            return Err(TextSendError::Scope);
        }
    }
    Ok(id.to_owned())
}

/// The selected caller already owns the account and accepted original attempt.
/// Both direct personal drafts and registered connectors use the same bridge
/// journal (plain draft ID or draft:generation). Send once; no fallback, no
/// redirect, no retry and no local claim of definite non-submission.
pub fn send_original_text(
    base: &str,
    token: &str,
    timeout: Duration,
    scope: [&str; 4],
    text: &str,
) -> Result<String, TextSendError> {
    let fixed = prepare(base, token, timeout, scope, text)?;
    let agent = ureq::AgentBuilder::new()
        .timeout(fixed.timeout)
        .redirects(0)
        .build();
    let response = match agent
        .post(&fixed.endpoint)
        .set("Host", "127.0.0.1")
        .set("Authorization", &format!("Bearer {}", fixed.token))
        .set("Content-Type", "application/json")
        .send_string(&fixed.payload)
    {
        Ok(response) => response,
        Err(ureq::Error::Status(status, _)) => return Err(TextSendError::Status(status)),
        Err(ureq::Error::Transport(_)) => return Err(TextSendError::Transport),
    };
    decode(response.status(), response.into_reader(), scope[0])
}
