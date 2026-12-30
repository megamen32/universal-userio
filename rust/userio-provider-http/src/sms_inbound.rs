//! Fixed ordinary Android SMS inbound read using the existing gateway config.
//! This does not select an account, acquire credentials, or send messages.
use std::io::Read;
use std::time::Duration;
use userio_core::sms_gateway_http_transport::{
    ExistingSmsGatewayHttpRunner, FixedInboundHttpRequest, InboundHttpError, InboundHttpResponse,
    SmsInboundHttpAdapter,
};
use userio_core::sms_gateway_inbound::{
    read_timestamped_inbound, ExistingInboundScope, TimestampedGatewayError,
    TimestampedInboundCandidate,
};
use userio_core::sms_gateway_timestamp::VerifiedNaiveTimezone;

#[derive(Debug, PartialEq, Eq)]
pub enum SmsHttpError {
    InvalidConfig,
    Transport,
    RedirectRefused,
}

// Runtime-owned existing configuration, never request JSON or Debug-printed.
pub struct ExistingSmsReadConfig {
    pub url: String,
    pub token: String,
}

struct SmsHttpRequest {
    url: String,
    timeout: Duration,
    content_type: &'static str,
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
            response
                .into_reader()
                .read_to_end(&mut body)
                .map_err(|_| SmsHttpError::Transport)?;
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
        let origin = url::Url::parse(&config.url).map_err(|_| SmsHttpError::InvalidConfig)?;
        if !matches!(origin.scheme(), "http" | "https")
            || !origin.has_host()
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
            || config.token.is_empty()
            || config.token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
            || matches!(&scope, ExistingInboundScope::Device(id) if id.is_empty())
        {
            return Err(SmsHttpError::InvalidConfig);
        }
        Ok(Self {
            url: config.url.trim_end_matches('/').to_owned(),
            token: config.token,
            scope,
            runner,
        })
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
        self.runner.get(
            &SmsHttpRequest {
                url: format!("{}{}", self.url, request.relative_path()),
                timeout: Duration::from_secs(request.timeout_seconds()),
                content_type: request.content_type(),
            },
            &self.token,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    use userio_core::sms_gateway_inbound::GatewayReadError;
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
}
