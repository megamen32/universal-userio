//! One fixed read request of the existing account-bound VK personal client.
//! The caller retains the verified identity, permission, peer and rate budget.
//! No caller-supplied host/method, credentials acquisition, mutation or retry.
use serde_json::Value;
use std::{io::Read, time::Duration};

const API_URL: &str = "https://api.vk.ru/method/messages.getHistory";
const MAX_BYTES: u64 = 2_000_000;

#[derive(Debug, PartialEq, Eq)]
pub enum HistoryHttpError {
    Configuration,
    Transport,
    TooLarge,
    InvalidResponse,
}

struct FixedRequest {
    url: &'static str,
    timeout: Duration,
    content_type: &'static str,
    accept: &'static str,
    body: String,
}

struct Response {
    status: u16,
    body: Vec<u8>,
}

fn read_with(
    token: &str,
    peer_id: i64,
    count: u32,
    offset: u64,
    run: impl FnOnce(FixedRequest) -> Result<Response, HistoryHttpError>,
) -> Result<Value, HistoryHttpError> {
    if !(10..=4096).contains(&token.chars().count()) || peer_id == 0 || !(1..=100).contains(&count)
    {
        return Err(HistoryHttpError::Configuration);
    }
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("access_token", token)
        .append_pair("v", "5.199")
        .append_pair("peer_id", &peer_id.to_string())
        .append_pair("count", &count.to_string())
        .append_pair("offset", &offset.to_string())
        .finish();
    let response = run(FixedRequest {
        url: API_URL,
        timeout: Duration::from_secs(12),
        content_type: "application/x-www-form-urlencoded",
        accept: "application/json",
        body,
    })?;
    finish_response(response)
}
fn finish_response(response: Response) -> Result<Value, HistoryHttpError> {
    if !(200..300).contains(&response.status) {
        return Err(HistoryHttpError::Transport);
    }
    if response.body.len() as u64 > MAX_BYTES {
        return Err(HistoryHttpError::TooLarge);
    }
    let value: Value =
        serde_json::from_slice(&response.body).map_err(|_| HistoryHttpError::InvalidResponse)?;
    if !value.is_object() {
        return Err(HistoryHttpError::InvalidResponse);
    }
    // Existing caller parses the API envelope and retains exact typed
    // permission/rate limit decisions and page/peer checks.
    Ok(value)
}

fn conversations_with(
    token: &str,
    offset: u64,
    count: u32,
    run: impl FnOnce(FixedRequest) -> Result<Response, HistoryHttpError>,
) -> Result<Value, HistoryHttpError> {
    if !(10..=4096).contains(&token.chars().count()) || !(1..=100).contains(&count) {
        return Err(HistoryHttpError::Configuration);
    }
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("access_token", token)
        .append_pair("v", "5.199")
        .append_pair("offset", &offset.to_string())
        .append_pair("count", &count.to_string())
        .append_pair("extended", "1")
        .finish();
    finish_response(run(FixedRequest {
        url: "https://api.vk.ru/method/messages.getConversations",
        timeout: Duration::from_secs(12),
        content_type: "application/x-www-form-urlencoded",
        accept: "application/json",
        body,
    })?)
}
pub fn read_conversations(token: &str, offset: u64, count: u32) -> Result<Value, HistoryHttpError> {
    conversations_with(token, offset, count, http)
}

fn http(request: FixedRequest) -> Result<Response, HistoryHttpError> {
    let agent = ureq::AgentBuilder::new()
        .timeout(request.timeout)
        .redirects(0)
        .build();
    let response = agent
        .post(request.url)
        .set("Accept", request.accept)
        .set("Content-Type", request.content_type)
        .send_string(&request.body)
        .map_err(|_| HistoryHttpError::Transport)?;
    let status = response.status();
    let mut body = Vec::new();
    response
        .into_reader()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut body)
        .map_err(|_| HistoryHttpError::Transport)?;
    Ok(Response { status, body })
}

pub fn read_history(
    token: &str,
    peer_id: i64,
    count: u32,
    offset: u64,
) -> Result<Value, HistoryHttpError> {
    read_with(token, peer_id, count, offset, http)
}

#[cfg(test)]
#[path = "vk_history_tests.rs"]
mod tests;
