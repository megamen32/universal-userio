//! Fixed original Android SMS gateway journal read. The existing caller
//! selects the owner/account and optional device; no send or queue mutation.
use serde_json::Value;
use std::{io::Read, time::Duration};
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(8);
const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum OriginalStatusError {
    Configuration,
    Transport,
    Status(u16),
    Response,
    Scope,
}

struct FixedRequest<'a> {
    url: Url,
    token: &'a str,
    key: &'a str,
}

fn sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn request<'a>(
    base: &str,
    token: &'a str,
    recipient_hash: &str,
    body_hash: &str,
    key: &'a str,
    device_id: &str,
) -> Result<FixedRequest<'a>, OriginalStatusError> {
    let origin = Url::parse(base).map_err(|_| OriginalStatusError::Configuration)?;
    if !crate::http_endpoint_shape::valid_read_endpoint(&origin)
        || token.is_empty()
        || token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
        || key.is_empty()
        || key.len() > 1024
        || !key.bytes().all(|b| (b'!'..=b'~').contains(&b))
        || device_id.len() > 1024
        || !sha256(recipient_hash)
        || !sha256(body_hash)
    {
        return Err(OriginalStatusError::Configuration);
    }
    let mut url = Url::parse(&format!(
        "{}/v1/original-send",
        origin.as_str().trim_end_matches('/')
    ))
    .map_err(|_| OriginalStatusError::Configuration)?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("recipient_sha256", recipient_hash);
        query.append_pair("body_sha256", body_hash);
        if !device_id.is_empty() {
            query.append_pair("device_id", device_id);
        }
    }
    Ok(FixedRequest { url, token, key })
}

fn decode(
    status: u16,
    reader: impl Read,
    device_id: &str,
) -> Result<Option<Value>, OriginalStatusError> {
    if status == 404 {
        return Ok(None);
    }
    if ![200, 202].contains(&status) {
        return Err(OriginalStatusError::Status(status));
    }
    let mut raw = Vec::new();
    reader
        .take(MAX_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|_| OriginalStatusError::Response)?;
    if raw.len() as u64 > MAX_BYTES {
        return Err(OriginalStatusError::Response);
    }
    let row: Value = serde_json::from_slice(&raw).map_err(|_| OriginalStatusError::Response)?;
    if !row.is_object() || row["id"].is_null() {
        return Err(OriginalStatusError::Response);
    }
    if !device_id.is_empty() && row["device_id"].as_str() != Some(device_id) {
        return Err(OriginalStatusError::Scope);
    }
    if !matches!(
        row["status"].as_str(),
        Some("sent" | "ok" | "queued_for_device" | "sending" | "unknown" | "expired" | "failed")
    ) {
        return Err(OriginalStatusError::Response);
    }
    Ok(Some(row))
}

/// This effect receives hashes only, the original durable key and already
/// selected gateway/device. A 404 is absence, never proof of non-delivery.
pub fn read_original_status(
    base: &str,
    token: &str,
    recipient_hash: &str,
    body_hash: &str,
    key: &str,
    device_id: &str,
) -> Result<Option<Value>, OriginalStatusError> {
    let fixed = request(base, token, recipient_hash, body_hash, key, device_id)?;
    let agent = ureq::AgentBuilder::new()
        .timeout(TIMEOUT)
        .redirects(0)
        .build();
    let get = agent
        .get(fixed.url.as_str())
        .set("Authorization", &format!("Bearer {}", fixed.token))
        .set("Content-Type", "application/json")
        .set("Idempotency-Key", fixed.key);
    match get.call() {
        Ok(response) => decode(response.status(), response.into_reader(), device_id),
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(ureq::Error::Status(status, _)) => Err(OriginalStatusError::Status(status)),
        Err(ureq::Error::Transport(_)) => Err(OriginalStatusError::Transport),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_original_gateway_request_and_status_contract() {
        let recipient = "a".repeat(64);
        let body = "b".repeat(64);
        let fixed = request(
            "http://fixture.invalid/gateway",
            "synthetic-token",
            &recipient,
            &body,
            "fixture-draft",
            "fixture/device",
        )
        .unwrap();
        assert_eq!(fixed.url.as_str(),format!("http://fixture.invalid/gateway/v1/original-send?recipient_sha256={recipient}&body_sha256={body}&device_id=fixture%2Fdevice"));
        assert_eq!(fixed.token, "synthetic-token");
        assert_eq!(fixed.key, "fixture-draft");
        let account = request(
            "http://fixture.invalid",
            "synthetic-token",
            &recipient,
            &body,
            "fixture-draft",
            "",
        )
        .unwrap();
        assert!(!account.url.query().unwrap().contains("device_id"));
        let row = br#"{"id":"fixture-receipt","status":"sent","device_id":"fixture/device"}"#;
        assert_eq!(
            decode(202, &row[..], "fixture/device").unwrap().unwrap()["status"],
            "sent"
        );
        assert_eq!(
            decode(200, &row[..], "foreign"),
            Err(OriginalStatusError::Scope)
        );
        assert_eq!(decode(404, &[][..], ""), Ok(None));
        assert_eq!(
            decode(201, &row[..], ""),
            Err(OriginalStatusError::Status(201))
        );
        assert_eq!(
            decode(302, &[][..], ""),
            Err(OriginalStatusError::Status(302))
        );
        assert_eq!(
            decode(200, &b"{}"[..], ""),
            Err(OriginalStatusError::Response)
        );
        assert!(request(
            "http://fixture.invalid",
            "token",
            "raw recipient",
            &body,
            "key",
            ""
        )
        .is_err());
        assert!(request(
            "http://fixture.invalid/?x=y",
            "token",
            &recipient,
            &body,
            "key",
            ""
        )
        .is_err());
        assert!(request(
            "http://fixture.invalid",
            "token",
            &recipient,
            &body,
            "bad\nheader",
            ""
        )
        .is_err());
    }
}
