//! Existing configured WhatsApp bridge queue read effect.
//! GET /messages consumes that queue, even though the SDK names this a read.
//! No route selection per read, acknowledgement, sends, token acquisition or
//! provider/account selection. The caller supplies its existing configuration.
use serde_json::Value;
use std::{io::Read, time::Duration};
use url::Url;
use userio_core::WhatsAppBridgeDrain;

pub const DEFAULT_QUEUE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BODY_BYTES: u64 = 4 * 1024 * 1024;
const LEGACY_HOST: &str = "127.0.0.1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueHttpError {
    UnsupportedConfiguration,
    Transport,
    HttpStatus(u16),
    ResponseRead,
    ResponseTooLarge,
    InvalidJson,
}

/// Already selected legacy bridge inputs; token is borrowed from the current
/// runtime, never loaded, copied to logs, or returned in errors.
pub struct WhatsAppQueueHttp<'a> {
    endpoint: String,
    token: Option<&'a str>,
    timeout: Duration,
}

impl<'a> WhatsAppQueueHttp<'a> {
    pub fn from_existing_config(
        base_url: &Url,
        token: Option<&'a str>,
        timeout: Duration,
    ) -> Result<Self, QueueHttpError> {
        // Only ordinary configured HTTP base URLs are supported. Ambiguous
        // URL components must not transform the fixed queue path.
        if !crate::http_endpoint_shape::valid_read_endpoint(base_url) || timeout.is_zero() {
            return Err(QueueHttpError::UnsupportedConfiguration);
        }
        let endpoint = format!("{}/messages", base_url.as_str().trim_end_matches('/'));
        let token = token.filter(|token| !token.is_empty());
        Ok(Self {
            endpoint,
            token,
            timeout,
        })
    }

    fn drain_with(
        &self,
        request: impl FnOnce(&Self) -> Result<Value, QueueHttpError>,
    ) -> Result<Value, QueueHttpError> {
        // No retries: the upstream GET is a queue-consuming operation.
        request(self)
    }

    fn drain_http(&self) -> Result<Value, QueueHttpError> {
        // One new agent, so no stale pooled connection retry. No redirects to
        // a different endpoint and no reissuing a possibly consumed drain.
        let agent = ureq::AgentBuilder::new()
            .timeout(self.timeout)
            .redirects(0)
            .build();
        let mut request = agent.get(&self.endpoint).set("Host", LEGACY_HOST);
        if let Some(token) = self.token {
            request = request.set("Authorization", &format!("Bearer {token}"));
        }
        let response = match request.call() {
            Ok(response) => response,
            Err(ureq::Error::Status(status, _)) => return Err(QueueHttpError::HttpStatus(status)),
            Err(ureq::Error::Transport(_)) => return Err(QueueHttpError::Transport),
        };
        decode_response(response.status(), response.into_reader())
    }
}

fn decode_response(status: u16, reader: impl Read) -> Result<Value, QueueHttpError> {
    if !(200..300).contains(&status) {
        return Err(QueueHttpError::HttpStatus(status));
    }
    let mut raw = Vec::new();
    reader
        .take(MAX_BODY_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(|_| QueueHttpError::ResponseRead)?;
    if raw.len() as u64 > MAX_BODY_BYTES {
        return Err(QueueHttpError::ResponseTooLarge);
    }
    if raw.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&raw).map_err(|_| QueueHttpError::InvalidJson)
}

impl WhatsAppBridgeDrain for WhatsAppQueueHttp<'_> {
    type Error = QueueHttpError;

    fn drain_once(&mut self) -> Result<Value, Self::Error> {
        self.drain_with(Self::drain_http)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io};

    #[test]
    fn exact_fixed_legacy_request_and_response_fixture() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../tests/fixtures/whatsapp_queue_http_v1.json"
        ))
        .unwrap();
        for row in cases {
            let base = Url::parse(row["base"].as_str().unwrap()).unwrap();
            let timeout = Duration::from_millis(row["timeout_ms"].as_u64().unwrap());
            let transport =
                WhatsAppQueueHttp::from_existing_config(&base, row["token"].as_str(), timeout)
                    .unwrap();
            let calls = Cell::new(0);
            let result = transport.drain_with(|configured| {
                calls.set(calls.get() + 1);
                assert_eq!(configured.endpoint, row["endpoint"].as_str().unwrap());
                assert_eq!(configured.timeout, timeout);
                assert_eq!(LEGACY_HOST, "127.0.0.1");
                assert_eq!(
                    configured.token,
                    row["token"].as_str().filter(|v| !v.is_empty())
                );
                decode_response(200, row["body"].as_str().unwrap().as_bytes())
            });
            assert_eq!(calls.get(), 1);
            // Python client drains null/empty as []; the existing core port
            // performs the same truthy-to-empty conversion.
            let got = result.unwrap();
            let got = if got.is_null() || got == Value::Bool(false) {
                Value::Array(Vec::new())
            } else {
                got
            };
            assert_eq!(got, row["expected"]);
        }
    }

    #[test]
    fn errors_are_not_successful_empty_reads_or_retried() {
        let base = Url::parse("http://bridge.invalid").unwrap();
        let transport =
            WhatsAppQueueHttp::from_existing_config(&base, None, DEFAULT_QUEUE_TIMEOUT).unwrap();
        let calls = Cell::new(0);
        let got = transport.drain_with(|_| {
            calls.set(calls.get() + 1);
            Err(QueueHttpError::Transport)
        });
        assert_eq!(got, Err(QueueHttpError::Transport));
        assert_eq!(calls.get(), 1);
        assert_eq!(
            decode_response(302, &b"[]"[..]),
            Err(QueueHttpError::HttpStatus(302))
        );
        assert_eq!(
            decode_response(500, &b"[]"[..]),
            Err(QueueHttpError::HttpStatus(500))
        );
        assert_eq!(
            decode_response(200, &b"invalid"[..]),
            Err(QueueHttpError::InvalidJson)
        );
        assert_eq!(
            decode_response(200, io::repeat(b' ').take(MAX_BODY_BYTES + 1)),
            Err(QueueHttpError::ResponseTooLarge)
        );
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::Other, "fixture"))
            }
        }
        assert_eq!(
            decode_response(200, Broken),
            Err(QueueHttpError::ResponseRead)
        );
    }

    #[test]
    fn ambiguous_config_cannot_change_fixed_path() {
        for base in [
            "http://bridge.invalid/?query=yes",
            "http://bridge.invalid/#fragment",
        ] {
            assert!(matches!(
                WhatsAppQueueHttp::from_existing_config(
                    &Url::parse(base).unwrap(),
                    None,
                    DEFAULT_QUEUE_TIMEOUT,
                ),
                Err(QueueHttpError::UnsupportedConfiguration)
            ));
        }
    }
}
