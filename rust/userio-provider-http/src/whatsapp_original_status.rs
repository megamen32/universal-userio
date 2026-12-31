//! Fixed, existing WhatsApp bridge original send-journal GET. No queue drain,
//! send, account acquisition, redirect or automatically retried mutation.
use serde_json::Value;
use std::{io::Read, time::Duration};
use url::Url;

const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum OriginalStatusError {
    Configuration,
    Transport,
    Status(u16),
    Response,
    Scope,
}

struct OriginalStatusRequest<'a> {
    url: Url,
    token: &'a str,
    timeout: Duration,
}

fn request<'a>(
    base: &str,
    token: &'a str,
    timeout: Duration,
    scope: [&str; 4],
) -> Result<OriginalStatusRequest<'a>, OriginalStatusError> {
    let origin = Url::parse(base).map_err(|_| OriginalStatusError::Configuration)?;
    if !crate::http_endpoint_shape::valid_read_endpoint(&origin)
        || timeout.is_zero()
        || token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
        || scope.iter().any(|v| v.is_empty())
    {
        return Err(OriginalStatusError::Configuration);
    }
    let mut url = Url::parse(&format!(
        "{}/send-attempt",
        origin.as_str().trim_end_matches('/')
    ))
    .map_err(|_| OriginalStatusError::Configuration)?;
    url.query_pairs_mut().extend_pairs([
        ("chat_id", scope[0]),
        ("user_id", scope[1]),
        ("account_ref", scope[2]),
        ("attempt_id", scope[3]),
    ]);
    Ok(OriginalStatusRequest {
        url,
        token,
        timeout,
    })
}

fn decode(
    status: u16,
    reader: impl Read,
    scope: [&str; 4],
) -> Result<Option<Value>, OriginalStatusError> {
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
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
    if !row.is_object()
        || row["chat_id"].as_str() != Some(scope[0])
        || row["account_ref"].as_str() != Some(scope[2])
        || row["attempt_id"].as_str() != Some(scope[3])
    {
        return Err(OriginalStatusError::Scope);
    }
    Ok(Some(row))
}

/// Scope is supplied by the existing authorized host caller; not public ABI
/// authority. The configured bridge token belongs only to that fixed GET.
pub fn read_original_status(
    base: &str,
    token: &str,
    timeout: Duration,
    scope: [&str; 4],
) -> Result<Option<Value>, OriginalStatusError> {
    let fixed = request(base, token, timeout, scope)?;
    let agent = ureq::AgentBuilder::new()
        .timeout(fixed.timeout)
        .redirects(0)
        .build();
    let mut get = agent.get(fixed.url.as_str()).set("Host", "127.0.0.1");
    if !fixed.token.is_empty() {
        get = get.set("Authorization", &format!("Bearer {}", fixed.token));
    }
    match get.call() {
        Ok(response) => decode(response.status(), response.into_reader(), scope),
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(ureq::Error::Status(status, _)) => Err(OriginalStatusError::Status(status)),
        Err(ureq::Error::Transport(_)) => Err(OriginalStatusError::Transport),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SCOPE: [&str; 4] = [
        "fixture+/chat",
        "fixture owner",
        "whatsapp:fixture:account-1",
        "draft:2",
    ];

    #[test]
    fn exact_configured_get_and_readback_scope() {
        let fixed = request(
            "http://fixture.invalid/bridge",
            "synthetic-token",
            Duration::from_secs(30),
            SCOPE,
        )
        .unwrap();
        assert_eq!(fixed.url.as_str(),"http://fixture.invalid/bridge/send-attempt?chat_id=fixture%2B%2Fchat&user_id=fixture+owner&account_ref=whatsapp%3Afixture%3Aaccount-1&attempt_id=draft%3A2");
        assert_eq!(fixed.token, "synthetic-token");
        let body = br#"{"chat_id":"fixture+/chat","account_ref":"whatsapp:fixture:account-1","attempt_id":"draft:2","state":"sent"}"#;
        assert_eq!(
            decode(200, &body[..], SCOPE).unwrap().unwrap()["state"],
            "sent"
        );
        assert_eq!(decode(404, &[][..], SCOPE), Ok(None));
        assert_eq!(
            decode(302, &[][..], SCOPE),
            Err(OriginalStatusError::Status(302))
        );
        assert_eq!(
            decode(200, &b"{}"[..], SCOPE),
            Err(OriginalStatusError::Scope)
        );
        assert_eq!(
            decode(200, &b"null"[..], SCOPE),
            Err(OriginalStatusError::Scope)
        );
        assert_eq!(
            decode(200, &b"broken"[..], SCOPE),
            Err(OriginalStatusError::Response)
        );
        for base in [
            "http://fixture.invalid/?x=y",
            "http://user:pass@fixture.invalid",
            "file:///tmp/fixture",
        ] {
            assert!(request(base, "", Duration::from_secs(30), SCOPE).is_err());
        }
        assert!(request(
            "http://fixture.invalid",
            "bad\nheader",
            Duration::from_secs(30),
            SCOPE
        )
        .is_err());
        assert!(request(
            "http://fixture.invalid",
            "",
            Duration::from_secs(30),
            ["", "u", "a", "t"]
        )
        .is_err());
    }
}
