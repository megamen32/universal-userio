//! Fixed ordinary Android SMS inbound read using the existing gateway config.
//! This does not select an account, acquire credentials, or send messages.
use std::io::Read;
use std::time::Duration;
use userio_core::sms_gateway_http_transport::{
    ExistingSmsGatewayHttpRunner, FixedInboundHttpRequest, InboundHttpError, InboundHttpResponse,
    SmsInboundHttpAdapter,
};
use userio_core::sms_gateway_inbound::{
    read_inbound, read_timestamped_inbound, ExistingInboundScope, GatewayReadError,
    InboundCandidate, TimestampedGatewayError, TimestampedInboundCandidate,
};
use userio_core::sms_gateway_timestamp::VerifiedNaiveTimezone;
use userio_core::sms_native_history::{observe_page, HistoryCursor, HistoryPage, HistoryRequest};

const MAX_NATIVE_HISTORY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum SmsHttpError {
    InvalidConfig,
    Transport,
    RedirectRefused,
    HistoryScopeUnavailable,
    InvalidHistory,
    HistoryTooLarge,
}

// Runtime-owned existing configuration, never request JSON or Debug-printed.
pub struct ExistingSmsReadConfig {
    pub url: String,
    pub token: String,
}

impl ExistingSmsReadConfig {
    /// Pure validation of the same existing config consumed by the fixed
    /// client. This never selects a scope or opens a transport.
    pub fn checked(self) -> Result<Self, SmsHttpError> {
        let origin = url::Url::parse(&self.url).map_err(|_| SmsHttpError::InvalidConfig)?;
        if !crate::http_endpoint_shape::valid_read_endpoint(&origin)
            || self.token.is_empty()
            || self.token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
        {
            return Err(SmsHttpError::InvalidConfig);
        }
        Ok(self)
    }
}

struct SmsHttpRequest {
    url: String,
    timeout: Duration,
    content_type: &'static str,
    max_response_bytes: Option<usize>,
}

trait SmsRequestRunner {
    fn get(
        &mut self,
        request: &SmsHttpRequest,
        token: &str,
    ) -> Result<InboundHttpResponse, SmsHttpError>;
}

struct UreqSmsRunner;
impl SmsRequestRunner for UreqSmsRunner {
    fn get(
        &mut self,
        request: &SmsHttpRequest,
        token: &str,
    ) -> Result<InboundHttpResponse, SmsHttpError> {
        // Do not forward the existing bearer to a redirect target.
        let agent = ureq::AgentBuilder::new()
            .timeout(request.timeout)
            .redirects(0)
            .build();
        let response = match agent
            .get(&request.url)
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", request.content_type)
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(ureq::Error::Transport(_)) => return Err(SmsHttpError::Transport),
        };
        let status = response.status();
        if (300..400).contains(&status) {
            return Err(SmsHttpError::RedirectRefused);
        }
        let mut body = Vec::new();
        // Non-success response bodies are not consumed or disclosed.
        if [200, 202].contains(&status) {
            let reader = response.into_reader();
            if let Some(max) = request.max_response_bytes {
                reader
                    .take(max as u64 + 1)
                    .read_to_end(&mut body)
                    .map_err(|_| SmsHttpError::Transport)?;
                if body.len() > max {
                    return Err(SmsHttpError::HistoryTooLarge);
                }
            } else {
                // Preserve the existing inbound path unchanged.
                let mut reader = reader;
                reader
                    .read_to_end(&mut body)
                    .map_err(|_| SmsHttpError::Transport)?;
            }
        }
        Ok(InboundHttpResponse { status, body })
    }
}

pub struct SmsInboundHttpClient {
    url: String,
    token: String,
    scope: ExistingInboundScope,
    runner: Box<dyn SmsRequestRunner>,
}

impl SmsInboundHttpClient {
    pub fn from_existing_config(
        config: ExistingSmsReadConfig,
        scope: ExistingInboundScope,
    ) -> Result<Self, SmsHttpError> {
        Self::with_runner(config, scope, Box::new(UreqSmsRunner))
    }

    fn with_runner(
        config: ExistingSmsReadConfig,
        scope: ExistingInboundScope,
        runner: Box<dyn SmsRequestRunner>,
    ) -> Result<Self, SmsHttpError> {
        let config = config.checked()?;
        if matches!(&scope, ExistingInboundScope::Device(id) if id.is_empty()) {
            return Err(SmsHttpError::InvalidConfig);
        }
        Ok(Self {
            url: config.url.trim_end_matches('/').to_owned(),
            token: config.token,
            scope,
            runner,
        })
    }

    /// One already-bound native gateway-account history read. The existing
    /// configured scope is not selected by the cursor; device scope refuses
    /// before any request. Returned metadata is untrusted, not delivery/ACK.
    pub fn read_native_history(
        &mut self,
        cursor: &HistoryCursor,
        timezone: Option<&dyn VerifiedNaiveTimezone>,
    ) -> Result<HistoryPage, SmsHttpError> {
        let decoded = self.read_native_history_json(&cursor.request())?;
        observe_page(cursor, &decoded, timezone).map_err(|_| SmsHttpError::InvalidHistory)
    }

    /// The same fixed native GET with bounded continuation, leaving the
    /// currently configured host's timezone and receipt/cursor writes alone.
    pub fn read_native_history_json(
        &mut self,
        fixed: &HistoryRequest,
    ) -> Result<serde_json::Value, SmsHttpError> {
        if self.scope != ExistingInboundScope::GatewayAccount {
            return Err(SmsHttpError::HistoryScopeUnavailable);
        }
        let response = self.runner.get(
            &SmsHttpRequest {
                url: format!("{}{}", self.url, fixed.relative_path()),
                timeout: Duration::from_secs(fixed.timeout_seconds()),
                content_type: "application/json",
                max_response_bytes: Some(MAX_NATIVE_HISTORY_BYTES),
            },
            &self.token,
        )?;
        if (300..400).contains(&response.status) {
            return Err(SmsHttpError::RedirectRefused);
        }
        if ![200, 202].contains(&response.status) {
            return Err(SmsHttpError::InvalidHistory);
        }
        if response.body.len() > MAX_NATIVE_HISTORY_BYTES {
            return Err(SmsHttpError::HistoryTooLarge);
        }
        let decoded =
            serde_json::from_slice(&response.body).map_err(|_| SmsHttpError::InvalidHistory)?;
        fixed
            .validate_response_position(&decoded)
            .map_err(|_| SmsHttpError::InvalidHistory)?;
        Ok(decoded)
    }

    /// The live Python host still owns its local-timezone conversion for
    /// naive ISO timestamps. Move the actual GET and scoped decode without
    /// guessing a timezone or exposing unrelated provider fields.
    pub fn read_candidates(
        &mut self,
    ) -> Result<Vec<InboundCandidate>, GatewayReadError<InboundHttpError<SmsHttpError>>> {
        let mut adapter = SmsInboundHttpAdapter::from_existing(Some(self));
        read_inbound(adapter.as_mut())
    }

    /// The bound native effect feeds the existing typed decode/time path.
    /// No default timezone is invented for naive provider timestamps.
    pub fn read(
        &mut self,
        timezone: Option<&dyn VerifiedNaiveTimezone>,
    ) -> Result<
        Vec<TimestampedInboundCandidate>,
        TimestampedGatewayError<InboundHttpError<SmsHttpError>>,
    > {
        let mut adapter = SmsInboundHttpAdapter::from_existing(Some(self));
        read_timestamped_inbound(adapter.as_mut(), timezone)
    }
}

impl ExistingSmsGatewayHttpRunner for SmsInboundHttpClient {
    type Error = SmsHttpError;

    fn admitted_scope(&self) -> Option<&ExistingInboundScope> {
        Some(&self.scope)
    }

    fn get_inbound(
        &mut self,
        request: &FixedInboundHttpRequest,
    ) -> Result<InboundHttpResponse, Self::Error> {
        let response = self.runner.get(
            &SmsHttpRequest {
                url: format!("{}{}", self.url, request.relative_path()),
                timeout: Duration::from_secs(request.timeout_seconds()),
                content_type: request.content_type(),
                max_response_bytes: Some(MAX_NATIVE_HISTORY_BYTES),
            },
            &self.token,
        )?;
        if response.body.len() > MAX_NATIVE_HISTORY_BYTES {
            return Err(SmsHttpError::HistoryTooLarge);
        }
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    type Seen = Rc<RefCell<Vec<(String, Duration, String, bool)>>>;

    struct Fake {
        seen: Seen,
        response: Result<InboundHttpResponse, SmsHttpError>,
    }
    impl SmsRequestRunner for Fake {
        fn get(
            &mut self,
            req: &SmsHttpRequest,
            token: &str,
        ) -> Result<InboundHttpResponse, SmsHttpError> {
            self.seen.borrow_mut().push((
                req.url.clone(),
                req.timeout,
                req.content_type.into(),
                token == "fixture-only",
            ));
            std::mem::replace(&mut self.response, Err(SmsHttpError::Transport))
        }
    }

    fn client(
        scope: ExistingInboundScope,
        response: Result<InboundHttpResponse, SmsHttpError>,
    ) -> (SmsInboundHttpClient, Seen) {
        let seen = Seen::default();
        let client = SmsInboundHttpClient::with_runner(
            ExistingSmsReadConfig {
                url: "https://gateway.invalid/prefix///".into(),
                token: "fixture-only".into(),
            },
            scope,
            Box::new(Fake {
                seen: seen.clone(),
                response,
            }),
        )
        .unwrap();
        (client, seen)
    }

    fn response(status: u16, body: &[u8]) -> Result<InboundHttpResponse, SmsHttpError> {
        Ok(InboundHttpResponse {
            status,
            body: body.to_vec(),
        })
    }

    #[test]
    fn exact_device_wire_and_existing_timestamp_projection() {
        let body = serde_json::json!({"messages":[
            {"id":"one","from":"fixture","body":"hello","receivedAt":"1970-01-01T00:00:01Z","device_id":"d +/é"},
            {"id":"other","from":"fixture","body":"other","receivedAt":"1970-01-01T00:00:02Z","device_id":"foreign"}
        ]});
        let (mut client, seen) = client(
            ExistingInboundScope::Device("d +/é".into()),
            response(202, body.to_string().as_bytes()),
        );
        let rows = client.read(None).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].candidate.message_id, "one");
        assert_eq!(rows[0].received_at, 1.0);
        assert_eq!(
            *seen.borrow(),
            vec![(
                "https://gateway.invalid/prefix/v1/inbound?device_id=d%20%2B%2F%C3%A9".into(),
                Duration::from_secs(8),
                "application/json".into(),
                true
            )]
        );
    }

    #[test]
    fn host_candidates_keep_naive_iso_and_reject_foreign_scope_before_import() {
        let body = serde_json::json!({"messages":[
            {"id":"one","from":"fixture","body":"hello","receivedAt":"2026-01-01T12:00:00","device_id":"device"},
            {"id":"other","from":"fixture","body":"other","receivedAt":"2026-01-01T12:00:01","device_id":"foreign"}
        ]});
        let (mut client, seen) = client(
            ExistingInboundScope::Device("device".into()),
            response(200, body.to_string().as_bytes()),
        );
        let rows = client.read_candidates().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].message_id, "one");
        assert_eq!(rows[0].received_at_raw, "2026-01-01T12:00:00");
        assert_eq!(seen.borrow().len(), 1);
        let oversized = vec![b' '; MAX_NATIVE_HISTORY_BYTES + 1];
        let (mut large, _) = self::client(
            ExistingInboundScope::GatewayAccount,
            response(200, &oversized),
        );
        assert!(large.read_candidates().is_err());
    }

    #[test]
    fn host_history_effect_keeps_raw_iso_and_validates_continuation() {
        let position = HistoryRequest::from_existing_position(20, 30, &[19, 18]).unwrap();
        let body = serde_json::json!({"next_after_id":22,"snapshot_id":30,"has_more":true,
            "pending_ids":[19],"messages":[{"receivedAt":"2026-01-01T12:00:00"}]});
        let (mut client, seen) = client(
            ExistingInboundScope::GatewayAccount,
            response(200, body.to_string().as_bytes()),
        );
        assert_eq!(client.read_native_history_json(&position).unwrap(), body);
        assert_eq!(seen.borrow()[0].0,"https://gateway.invalid/prefix/v1/history?after_id=20&snapshot_id=30&limit=100&pending_ids=19%2C18");
        assert_eq!(seen.borrow()[0].1, Duration::from_secs(65));
        let mut bad = body.clone();
        bad["next_after_id"] = serde_json::json!(19);
        let (mut refused, _) = self::client(
            ExistingInboundScope::GatewayAccount,
            response(200, bad.to_string().as_bytes()),
        );
        assert_eq!(
            refused.read_native_history_json(&position),
            Err(SmsHttpError::InvalidHistory)
        );
        let (mut foreign, trace) = self::client(
            ExistingInboundScope::Device("device".into()),
            response(200, body.to_string().as_bytes()),
        );
        assert_eq!(
            foreign.read_native_history_json(&position),
            Err(SmsHttpError::HistoryScopeUnavailable)
        );
        assert!(trace.borrow().is_empty());
    }

    #[test]
    fn gateway_account_and_error_classification() {
        let (mut client, seen) = client(
            ExistingInboundScope::GatewayAccount,
            response(200, b"{\"messages\":[]}"),
        );
        assert!(client.read(None).unwrap().is_empty());
        assert_eq!(
            seen.borrow()[0].0,
            "https://gateway.invalid/prefix/v1/inbound"
        );
        let (mut denied, seen) = self::client(
            ExistingInboundScope::GatewayAccount,
            response(401, b"ignored"),
        );
        assert_eq!(
            denied.read(None),
            Err(TimestampedGatewayError::Gateway(GatewayReadError::Effect(
                InboundHttpError::HttpStatus(401)
            )))
        );
        assert_eq!(seen.borrow().len(), 1);
        let (mut malformed, _) =
            self::client(ExistingInboundScope::GatewayAccount, response(200, b"[]"));
        assert_eq!(
            malformed.read(None),
            Err(TimestampedGatewayError::Gateway(GatewayReadError::Effect(
                InboundHttpError::InvalidObject
            )))
        );
        let (mut unavailable, _) = self::client(
            ExistingInboundScope::GatewayAccount,
            Err(SmsHttpError::Transport),
        );
        assert_eq!(
            unavailable.read(None),
            Err(TimestampedGatewayError::Gateway(GatewayReadError::Effect(
                InboundHttpError::Transport(SmsHttpError::Transport)
            )))
        );
    }
    #[test]
    fn exact_native_history_gateway_scope_and_fixed_wire() {
        let cursor = HistoryCursor::from_existing_json(Some(
            r#"{"after_id":22,"snapshot_id":0,"initialized":true,"pending_ids":[21,22]}"#,
        ))
        .unwrap();
        let body = br#"{"messages":[],"next_after_id":22,"snapshot_id":22,"has_more":false,"pending_ids":[21]}"#;
        let (mut client, seen) = client(ExistingInboundScope::GatewayAccount, response(200, body));
        let got = client.read_native_history(&cursor, None).unwrap();
        assert_eq!(got.selected_count(), 0);
        assert!(!got.reconciliation());
        assert_eq!(seen.borrow().as_slice(), &[("https://gateway.invalid/prefix/v1/history?after_id=22&snapshot_id=0&limit=100&pending_ids=21%2C22".to_owned(), Duration::from_secs(65), "application/json".into(), true)]);
    }

    #[test]
    fn native_history_device_scope_refuses_before_runner() {
        let cursor = HistoryCursor::from_existing_json(None).unwrap();
        let (mut client, seen) = client(
            ExistingInboundScope::Device("fixture".into()),
            response(200, b"{}"),
        );
        assert!(matches!(
            client.read_native_history(&cursor, None),
            Err(SmsHttpError::HistoryScopeUnavailable)
        ));
        assert!(seen.borrow().is_empty());
    }

    #[test]
    fn native_history_response_refuses_redirect_oversize_malformed() {
        let cursor = HistoryCursor::from_existing_json(None).unwrap();
        for (status, body, expected) in [
            (302, Vec::new(), SmsHttpError::RedirectRefused),
            (500, Vec::new(), SmsHttpError::InvalidHistory),
            (
                200,
                vec![b' '; MAX_NATIVE_HISTORY_BYTES + 1],
                SmsHttpError::HistoryTooLarge,
            ),
            (200, b"{}".to_vec(), SmsHttpError::InvalidHistory),
        ] {
            let (mut client, _) = client(
                ExistingInboundScope::GatewayAccount,
                response(status, &body),
            );
            assert!(matches!(client.read_native_history(&cursor,None),Err(err) if err == expected));
        }
    }
}
