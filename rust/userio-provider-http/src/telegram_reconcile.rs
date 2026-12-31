//! One fixed QR reconciliation POST. The existing peer authority and local
//! mirrored evidence checks remain in the caller. Reconciliation can mirror
//! rows into UserIO; it is not replayed and never sends or acknowledges reads.
use serde_json::{json, Value};
use std::{io::Read, time::Duration};

const MAX_BYTES: u64 = 2_000_000;

#[derive(Debug, PartialEq, Eq)]
pub enum ReconcileError {
    Configuration,
    Transport,
    Response,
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
    retry_after: Option<String>,
}

fn reconcile_with(
    base: &str,
    token: &str,
    account: &str,
    peer: &str,
    limit: u32,
    before_id: u32,
    run: impl FnOnce(FixedRequest<'_>) -> Result<Response, ReconcileError>,
) -> Result<Value, ReconcileError> {
    let base = crate::http_endpoint_shape::registry_endpoint_shape(base)
        .ok_or(ReconcileError::Configuration)?;
    let digits = peer.strip_prefix('-').unwrap_or(peer);
    if token.is_empty()
        || token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
        || account.is_empty()
        || !digits
            .as_bytes()
            .first()
            .is_some_and(|b| matches!(*b, b'1'..=b'9'))
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || !(1..=200).contains(&limit)
        || before_id > i32::MAX as u32
    {
        return Err(ReconcileError::Configuration);
    }
    let response = run(FixedRequest {
        endpoint: format!("{base}/reconcile"),
        token,
        timeout: Duration::from_secs(20),
        body: json!({"account_id":account,"peer_id":peer,"limit":limit,"before_id":before_id})
            .to_string(),
    })?;
    let body = if (200..300).contains(&response.status) {
        if response.body.len() as u64 > MAX_BYTES {
            return Err(ReconcileError::Response);
        }
        let value: Value =
            serde_json::from_slice(&response.body).map_err(|_| ReconcileError::Response)?;
        if !value.is_object() {
            return Err(ReconcileError::Response);
        }
        value
    } else {
        Value::Null
    };
    let retry_after = response.retry_after.filter(|value| {
        response.status == 429
            && value.len() <= 128
            && value.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
    });
    Ok(json!({"status":response.status,"body":body,"retry_after":retry_after}))
}

fn http(request: FixedRequest<'_>) -> Result<Response, ReconcileError> {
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
        Err(ureq::Error::Transport(_)) => return Err(ReconcileError::Transport),
    };
    let status = response.status();
    let retry_after = if status == 429 {
        response.header("Retry-After").map(str::to_owned)
    } else {
        None
    };
    let mut body = Vec::new();
    if (200..300).contains(&status) {
        response
            .into_reader()
            .take(MAX_BYTES + 1)
            .read_to_end(&mut body)
            .map_err(|_| ReconcileError::Response)?;
    }
    Ok(Response {
        status,
        body,
        retry_after,
    })
}

pub fn reconcile(
    base: &str,
    token: &str,
    account: &str,
    peer: &str,
    limit: u32,
    before_id: u32,
) -> Result<Value, ReconcileError> {
    reconcile_with(base, token, account, peer, limit, before_id, http)
}

#[cfg(test)]
#[path = "telegram_reconcile_tests.rs"]
mod tests;
