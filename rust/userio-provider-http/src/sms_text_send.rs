//! Fixed POST for the existing approved SMS gateway draft. The caller owns
//! the registered device/account, durable sending state and original draft
//! idempotency key. No route selection, retry or independent send authority.
use serde_json::{json, Value};
use std::{io::Read, time::Duration};

const MAX_RECEIPT_BYTES: u64 = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, PartialEq, Eq)]
pub enum SendError {
    Configuration,
    Transport,
    Status(u16),
    Response,
    Scope,
}

struct FixedSend<'a> {
    url: String,
    token: &'a str,
    key: &'a str,
    device_id: &'a str,
    body: String,
}

fn prepare<'a>(
    base: &str,
    token: &'a str,
    recipient: &str,
    text: &str,
    key: &'a str,
    device_id: &'a str,
) -> Result<FixedSend<'a>, SendError> {
    let origin = url::Url::parse(base).map_err(|_| SendError::Configuration)?;
    if !crate::http_endpoint_shape::valid_read_endpoint(&origin)
        || token.is_empty()
        || token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
        || key.is_empty()
        || key.len() > 1024
        || !key.bytes().all(|b| (b'!'..=b'~').contains(&b))
        || recipient.is_empty()
        || device_id.len() > 1024
    {
        return Err(SendError::Configuration);
    }
    let mut payload = json!({"to":recipient,"body":text});
    if !device_id.is_empty() {
        payload["device_id"] = json!(device_id);
    }
    Ok(FixedSend {
        url: format!("{}/v1/messages", origin.as_str().trim_end_matches('/')),
        token,
        key,
        device_id,
        body: payload.to_string(),
    })
}

fn decode(status: u16, body: impl Read, fixed: &FixedSend<'_>) -> Result<Value, SendError> {
    // Exact legacy successful statuses; every transport/HTTP/shape failure
    // remains unknown at the durable draft boundary, never proof of refusal.
    if ![200, 202].contains(&status) {
        return Err(SendError::Status(status));
    }
    let mut raw = Vec::new();
    body.take(MAX_RECEIPT_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|_| SendError::Response)?;
    if raw.len() as u64 > MAX_RECEIPT_BYTES {
        return Err(SendError::Response);
    }
    let row: Value = serde_json::from_slice(&raw).map_err(|_| SendError::Response)?;
    let receipt = row["id"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or(SendError::Response)?;
    let status = row["status"]
        .as_str()
        .filter(|v| matches!(*v, "accepted_by_android" | "queued_for_device"))
        .ok_or(SendError::Response)?;
    // Older accepted responses omit device; never infer a device identity.
    // If the gateway supplies it, a different selected device is uncertain.
    if !fixed.device_id.is_empty()
        && row.get("device_id").is_some()
        && row["device_id"].as_str() != Some(fixed.device_id)
    {
        return Err(SendError::Scope);
    }
    Ok(
        json!({"id":receipt,"status":status,"idempotency_key":fixed.key,"device_id":fixed.device_id}),
    )
}

fn execute(fixed: &FixedSend<'_>) -> Result<Value, SendError> {
    let agent = ureq::AgentBuilder::new()
        .timeout(TIMEOUT)
        .redirects(0)
        .build();
    let result = agent
        .post(&fixed.url)
        .set("Authorization", &format!("Bearer {}", fixed.token))
        .set("Content-Type", "application/json")
        .set("Idempotency-Key", fixed.key)
        .send_string(&fixed.body);
    match result {
        Ok(response) => decode(response.status(), response.into_reader(), fixed),
        Err(ureq::Error::Status(status, _)) => Err(SendError::Status(status)),
        Err(ureq::Error::Transport(_)) => Err(SendError::Transport),
    }
}

fn send_with(
    base: &str,
    token: &str,
    recipient: &str,
    text: &str,
    key: &str,
    device_id: &str,
    once: impl FnOnce(&FixedSend<'_>) -> Result<Value, SendError>,
) -> Result<Value, SendError> {
    let fixed = prepare(base, token, recipient, text, key, device_id)?;
    once(&fixed)
}

/// Send one already-admitted approved draft using the original stable key.
/// The return correlates the accepted response to this request's fixed key
/// and requested device; this is not proof of final handset delivery.
pub fn send_sms_text(
    base: &str,
    token: &str,
    recipient: &str,
    text: &str,
    key: &str,
    device_id: &str,
) -> Result<Value, SendError> {
    send_with(base, token, recipient, text, key, device_id, execute)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    #[test]
    fn exact_original_key_and_optional_device_payload() {
        for device in ["", "fixture/device"] {
            let calls = Cell::new(0);
            let got = send_with(
                "http://fixture.invalid/gateway/",
                "fictional",
                "+15550000001",
                " fiction ",
                "draft-key",
                device,
                |fixed| {
                    calls.set(calls.get() + 1);
                    assert_eq!(fixed.url, "http://fixture.invalid/gateway/v1/messages");
                    assert_eq!(fixed.key, "draft-key");
                    assert_eq!(fixed.token, "fictional");
                    let mut expected = json!({"to":"+15550000001","body":" fiction "});
                    if !device.is_empty() {
                        expected["device_id"] = json!(device);
                    }
                    assert_eq!(
                        serde_json::from_str::<Value>(&fixed.body).unwrap(),
                        expected
                    );
                    decode(
                        202,
                        br#"{"id":"receipt","status":"queued_for_device"}"#.as_slice(),
                        fixed,
                    )
                },
            )
            .unwrap();
            assert_eq!(calls.get(), 1);
            assert_eq!(
                got,
                json!({"id":"receipt","status":"queued_for_device","idempotency_key":"draft-key","device_id":device})
            );
        }
    }
    #[test]
    fn bad_key_never_calls_and_errors_never_replay() {
        let calls = Cell::new(0);
        assert_eq!(
            send_with(
                "https://fixture.invalid",
                "fictional",
                "+15550000001",
                "fiction",
                "",
                "",
                |_| {
                    calls.set(calls.get() + 1);
                    Err(SendError::Transport)
                }
            ),
            Err(SendError::Configuration)
        );
        assert_eq!(calls.get(), 0);
        for (status, body, error) in [
            (503, "{}", SendError::Status(503)),
            (307, "{}", SendError::Status(307)),
            (
                200,
                r#"{"id":"","status":"queued_for_device"}"#,
                SendError::Response,
            ),
            (
                202,
                r#"{"id":"receipt","status":"sending"}"#,
                SendError::Response,
            ),
            (
                202,
                r#"{"id":"receipt","status":"queued_for_device","device_id":"foreign"}"#,
                SendError::Scope,
            ),
        ] {
            let before = calls.get();
            let got = send_with(
                "https://fixture.invalid",
                "fictional",
                "+15550000001",
                "fiction",
                "draft",
                "fixture",
                |fixed| {
                    calls.set(calls.get() + 1);
                    decode(status, body.as_bytes(), fixed)
                },
            );
            assert_eq!(got, Err(error));
            assert_eq!(calls.get(), before + 1);
        }
    }
}
