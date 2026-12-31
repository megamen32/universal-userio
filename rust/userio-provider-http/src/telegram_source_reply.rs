//! One fixed source-bound QR reply after existing approved scope and probe.
//! No generic route, account acquisition, contact resolution or replay.
//! Original reply journal and receipt validation remain owned by the caller.
use serde_json::{json, Value};
use std::{io::Read, time::Duration};

const MAX_BYTES: u64 = 65_536;

#[derive(Debug, PartialEq, Eq)]
pub enum ReplyHttpError {
    Configuration,
    Transport,
    Response,
}

/// Exact original source already selected and approved by the caller.
pub struct SourceReply<'a> {
    pub account_ref: &'a str,
    pub chat_id: &'a str,
    pub message_id: &'a str,
    pub thread_id: &'a str,
    pub expected_text: &'a str,
    pub text: &'a str,
    pub request_id: &'a str,
    pub format: Option<&'a str>,
}

struct FixedRequest<'a> {
    endpoint: String,
    token: &'a str,
    timeout: Duration,
    body: String,
}
struct Response {
    status: u16,
    body: Vec<u8>,
}

fn positive_decimal(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(|b| matches!(*b, b'1'..=b'9'))
        && value.bytes().all(|b| b.is_ascii_digit())
}

fn message_id(value: &str) -> bool {
    positive_decimal(value) && value.parse::<i32>().is_ok()
}

fn send_with(
    base: &str,
    token: &str,
    timeout: u64,
    reply: SourceReply<'_>,
    run: impl FnOnce(FixedRequest<'_>) -> Result<Response, ReplyHttpError>,
) -> Result<Value, ReplyHttpError> {
    let base = crate::http_endpoint_shape::registry_endpoint_shape(base)
        .ok_or(ReplyHttpError::Configuration)?;
    if timeout == 0
        || token.is_empty()
        || token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
        || !reply
            .account_ref
            .strip_prefix("telegram:")
            .is_some_and(positive_decimal)
        || !positive_decimal(reply.chat_id.strip_prefix('-').unwrap_or(reply.chat_id))
        || !message_id(reply.message_id)
        || (!reply.thread_id.is_empty() && !message_id(reply.thread_id))
        || reply.text.trim().is_empty()
        || reply.text.chars().count() > 4096
        || reply.request_id.is_empty()
        || reply.request_id.trim() != reply.request_id
        || !matches!(reply.format, None | Some("telegram_markdown"))
    {
        return Err(ReplyHttpError::Configuration);
    }
    let mut body = json!({
        "account_id":reply.account_ref,"chat_id":reply.chat_id,
        "reply_to_id":reply.message_id,"thread_id":reply.thread_id,
        "expected_text":reply.expected_text,"body":reply.text,
        "request_id":reply.request_id,
    });
    if let Some(format) = reply.format {
        body["format"] = json!(format);
    }
    let response = run(FixedRequest {
        endpoint: format!("{base}/send"),
        token,
        timeout: Duration::from_secs(timeout),
        body: body.to_string(),
    })?;
    if response.body.len() as u64 > MAX_BYTES {
        return Err(ReplyHttpError::Response);
    }
    let value = serde_json::from_slice::<Value>(&response.body);
    let body = if (200..300).contains(&response.status) {
        let value = value.map_err(|_| ReplyHttpError::Response)?;
        if !value.is_object() {
            return Err(ReplyHttpError::Response);
        }
        value
    } else {
        // The existing caller classifies only status + bounded machine code
        // and submission marker. Do not expose arbitrary upstream error text.
        let mut clean = json!({});
        if let Ok(value) = value {
            if let Some(code) = value["code"].as_str().filter(|v| {
                !v.is_empty()
                    && v.len() <= 128
                    && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            }) {
                clean["code"] = json!(code);
            }
            if value["submitted"].is_boolean() || value["submitted"].as_str() == Some("unknown") {
                clean["submitted"] = value["submitted"].clone();
            }
        }
        clean
    };
    Ok(json!({"status":response.status,"body":body}))
}

fn http(request: FixedRequest<'_>) -> Result<Response, ReplyHttpError> {
    let agent = ureq::AgentBuilder::new()
        .timeout(request.timeout)
        .redirects(0)
        .build();
    let response = match agent
        .post(&request.endpoint)
        .set("Authorization", &format!("Bearer {}", request.token))
        .set("Content-Type", "application/json")
        .send_string(&request.body)
    {
        Ok(response) => response,
        Err(ureq::Error::Status(_, response)) => response,
        Err(ureq::Error::Transport(_)) => return Err(ReplyHttpError::Transport),
    };
    let status = response.status();
    let mut body = Vec::new();
    response
        .into_reader()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut body)
        .map_err(|_| ReplyHttpError::Response)?;
    Ok(Response { status, body })
}

pub fn send_source_reply(
    base: &str,
    token: &str,
    timeout: u64,
    reply: SourceReply<'_>,
) -> Result<Value, ReplyHttpError> {
    send_with(base, token, timeout, reply, http)
}

#[cfg(test)]
#[path = "telegram_source_reply_tests.rs"]
mod tests;
