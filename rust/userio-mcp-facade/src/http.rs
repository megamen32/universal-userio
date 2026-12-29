//! The only network I/O: contract v1 discovery and execute against a trusted
//! connector. Bearer from the token file on every request, no redirects,
//! bounded bodies, one attempt per call (never a retry).

use crate::config::Binding;
use crate::outcome::{self, Wire};
use serde_json::Value;
use std::io::Read;
use std::time::Duration;

const MAX_BODY: u64 = 4 * 1024 * 1024;

fn agent(timeout_ms: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_millis(timeout_ms))
        .redirects(0)
        .build()
}

fn token(b: &Binding) -> Option<String> {
    std::fs::read_to_string(&b.token_file)
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

fn body(resp: ureq::Response) -> Option<Value> {
    if (300..400).contains(&resp.status()) {
        return None;
    }
    let mut raw = Vec::new();
    resp.into_reader().take(MAX_BODY + 1).read_to_end(&mut raw).ok()?;
    if raw.len() as u64 > MAX_BODY {
        return None;
    }
    serde_json::from_slice(&raw).ok()
}

fn never_left(e: &ureq::Transport) -> bool {
    matches!(
        e.kind(),
        ureq::ErrorKind::Dns | ureq::ErrorKind::ConnectionFailed | ureq::ErrorKind::InvalidUrl
    )
}

/// Advertised operations, or `None` when discovery failed or was not clear.
pub fn discover(b: &Binding, timeout_ms: u64) -> Option<Vec<String>> {
    let tok = token(b)?;
    let resp = agent(timeout_ms)
        .get(&format!("{}/v1/capabilities", b.url))
        .set("Authorization", &format!("Bearer {tok}"))
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    outcome::capabilities(&body(resp)?)
}

/// One execute request. Exactly one attempt.
pub fn execute(b: &Binding, timeout_ms: u64, request: &Value) -> Wire {
    let Some(tok) = token(b) else { return Wire::NotSent };
    let sent = agent(timeout_ms)
        .post(&format!("{}/v1/execute", b.url))
        .set("Authorization", &format!("Bearer {tok}"))
        .set("Content-Type", "application/json")
        .send_string(&request.to_string());
    match sent {
        Ok(resp) | Err(ureq::Error::Status(_, resp)) => body(resp).map_or(Wire::Lost, Wire::Answer),
        Err(ureq::Error::Transport(t)) if never_left(&t) => Wire::NotSent,
        Err(_) => Wire::Lost,
    }
}
