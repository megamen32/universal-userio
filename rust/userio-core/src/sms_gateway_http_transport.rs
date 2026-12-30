//! Concrete fixed SMS gateway read adapter over an already authorized,
//! origin-bound HTTP runner. No URL/host/token/headers from request callers.
//! The existing runtime must supply the actual client; no client or scope
//! is constructed from user input, and native provider I/O is not activated.
use crate::sms_gateway_inbound::{BoundSmsInboundTransport, ExistingInboundScope, InboundRequest};
use serde_json::Value;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FixedInboundHttpRequest {
    relative_path: String,
}

impl FixedInboundHttpRequest {
    pub fn method(&self) -> &'static str {
        "GET"
    }
    pub fn relative_path(&self) -> &str {
        &self.relative_path
    }
    pub fn timeout_seconds(&self) -> u64 {
        8
    }
    pub fn content_type(&self) -> &'static str {
        "application/json"
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InboundHttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// A runtime-owned existing SMS client must already bind its origin, auth
/// and scope. The request type cannot be constructed by a caller or select a
/// different destination. Implementations should not follow redirects to a
/// different authority. No arbitrary HTTP method, request body or header API.
pub trait ExistingSmsGatewayHttpRunner {
    type Error;
    fn admitted_scope(&self) -> Option<&ExistingInboundScope>;
    fn get_inbound(
        &mut self,
        request: &FixedInboundHttpRequest,
    ) -> Result<InboundHttpResponse, Self::Error>;
}

#[derive(Debug, PartialEq)]
pub enum InboundHttpError<E> {
    ScopeUnavailable,
    ScopeMismatch,
    Transport(E),
    HttpStatus(u16),
    InvalidJson,
    InvalidObject,
}

/// Python urllib.parse.quote(device_id, safe='') leaves only RFC3986
/// unreserved bytes unchanged. The fixed path is never derived from input.
fn encode_device(device: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut result = String::new();
    for byte in device.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            result.push(char::from(byte));
        } else {
            result.push('%');
            result.push(char::from(HEX[usize::from(byte >> 4)]));
            result.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    result
}

pub struct SmsInboundHttpAdapter<'a, C> {
    client: &'a mut C,
}

impl<'a, C: ExistingSmsGatewayHttpRunner> SmsInboundHttpAdapter<'a, C> {
    /// The caller provides a bound client or no client; an absent scope does
    /// not become a gateway-wide default. No credentials or access are issued.
    pub fn from_existing(client: Option<&'a mut C>) -> Option<Self> {
        let client = client?;
        match client.admitted_scope()? {
            ExistingInboundScope::Device(id) if id.is_empty() => None,
            _ => Some(Self { client }),
        }
    }
}

impl<C: ExistingSmsGatewayHttpRunner> BoundSmsInboundTransport for SmsInboundHttpAdapter<'_, C> {
    type Error = InboundHttpError<C::Error>;

    fn admitted_scope(&self) -> Option<&ExistingInboundScope> {
        self.client.admitted_scope()
    }

    fn fetch_inbound(&mut self, request: &InboundRequest) -> Result<Value, Self::Error> {
        // Recheck the runner's currently held scope immediately before the
        // effect, including an explicit gateway-wide scope. A retained request
        // cannot be reused after the bound client changes devices.
        let scope = self
            .client
            .admitted_scope()
            .ok_or(InboundHttpError::ScopeUnavailable)?;
        match (scope, request.device_id()) {
            (ExistingInboundScope::GatewayAccount, None) => {}
            (ExistingInboundScope::Device(bound), Some(requested))
                if !bound.is_empty() && bound == requested => {}
            _ => return Err(InboundHttpError::ScopeMismatch),
        }
        let relative_path = match request.device_id() {
            None => request.path().to_owned(),
            Some(device) => format!("{}?device_id={}", request.path(), encode_device(device)),
        };
        let response = self
            .client
            .get_inbound(&FixedInboundHttpRequest { relative_path })
            .map_err(InboundHttpError::Transport)?;
        if !request.accepted_statuses().contains(&response.status) {
            return Err(InboundHttpError::HttpStatus(response.status));
        }
        // Decode only the existing JSON response. No response bytes or error
        // body are included in an error. Provider timestamp text stays raw
        // until its explicit native codec is verified.
        let result: Value =
            serde_json::from_slice(&response.body).map_err(|_| InboundHttpError::InvalidJson)?;
        if !result.is_object() {
            return Err(InboundHttpError::InvalidObject);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sms_gateway_inbound::{read_inbound, GatewayReadError};
    use serde_json::json;

    struct Fake {
        scope: Option<ExistingInboundScope>,
        response: Result<InboundHttpResponse, &'static str>,
        requests: Vec<FixedInboundHttpRequest>,
    }
    impl ExistingSmsGatewayHttpRunner for Fake {
        type Error = &'static str;
        fn admitted_scope(&self) -> Option<&ExistingInboundScope> {
            self.scope.as_ref()
        }
        fn get_inbound(
            &mut self,
            request: &FixedInboundHttpRequest,
        ) -> Result<InboundHttpResponse, Self::Error> {
            self.requests.push(request.clone());
            self.response.clone()
        }
    }
    fn response(status: u16, body: Value) -> Result<InboundHttpResponse, &'static str> {
        Ok(InboundHttpResponse {
            status,
            body: serde_json::to_vec(&body).unwrap(),
        })
    }
    fn row(device: Value, time: &str) -> Value {
        json!({"id":"fixture","from":"fixture-sender","body":"雪","receivedAt":time,"device_id":device})
    }
    #[test]
    fn exact_bound_fixed_read_and_raw_time() {
        let device = "fixture /雪?&+~";
        let mut fake = Fake {
            scope: Some(ExistingInboundScope::Device(device.into())),
            response: response(
                202,
                json!({"messages":[row(json!(device),"2026-01-01T04:00:00+04:00"),
                row(json!(device),"2026-01-01T00:00:00"),
                row(json!("foreign"),"2026-01-01T00:00:00Z")]}),
            ),
            requests: vec![],
        };
        let result =
            read_inbound(SmsInboundHttpAdapter::from_existing(Some(&mut fake)).as_mut()).unwrap();
        assert_eq!(fake.requests.len(), 1);
        let req = &fake.requests[0];
        assert_eq!(
            (
                req.method(),
                req.relative_path(),
                req.timeout_seconds(),
                req.content_type()
            ),
            (
                "GET",
                "/v1/inbound?device_id=fixture%20%2F%E9%9B%AA%3F%26%2B~",
                8,
                "application/json"
            )
        );
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].received_at_raw, "2026-01-01T04:00:00+04:00");
        assert_eq!(result[1].received_at_raw, "2026-01-01T00:00:00");
        assert_eq!(result[0].body, "雪");
    }

    #[test]
    fn no_scope_and_distinct_http_json_transport_errors() {
        let mut fake = Fake {
            scope: None,
            response: Err("fixture network error"),
            requests: vec![],
        };
        assert!(SmsInboundHttpAdapter::<Fake>::from_existing(None).is_none());
        assert!(SmsInboundHttpAdapter::from_existing(Some(&mut fake)).is_none());
        assert!(fake.requests.is_empty());
        fake.scope = Some(ExistingInboundScope::GatewayAccount);
        assert_eq!(
            read_inbound(SmsInboundHttpAdapter::from_existing(Some(&mut fake)).as_mut()),
            Err(GatewayReadError::Effect(InboundHttpError::Transport(
                "fixture network error"
            )))
        );
        assert_eq!(fake.requests[0].relative_path(), "/v1/inbound");
        fake.response = response(503, json!({"error":"fixture"}));
        assert_eq!(
            read_inbound(SmsInboundHttpAdapter::from_existing(Some(&mut fake)).as_mut()),
            Err(GatewayReadError::Effect(InboundHttpError::HttpStatus(503)))
        );
        fake.response = Ok(InboundHttpResponse {
            status: 200,
            body: b"invalid-json".to_vec(),
        });
        assert_eq!(
            read_inbound(SmsInboundHttpAdapter::from_existing(Some(&mut fake)).as_mut()),
            Err(GatewayReadError::Effect(InboundHttpError::InvalidJson))
        );
        fake.response = response(200, json!([]));
        assert_eq!(
            read_inbound(SmsInboundHttpAdapter::from_existing(Some(&mut fake)).as_mut()),
            Err(GatewayReadError::Effect(InboundHttpError::InvalidObject))
        );
        assert_eq!(fake.requests.len(), 4);
    }
    #[test]
    fn changed_bound_scope_refuses_before_http_call() {
        use std::cell::Cell;
        struct Changed {
            old: ExistingInboundScope,
            new: ExistingInboundScope,
            checks: Cell<usize>,
            calls: usize,
        }
        impl ExistingSmsGatewayHttpRunner for Changed {
            type Error = &'static str;
            fn admitted_scope(&self) -> Option<&ExistingInboundScope> {
                let checks = self.checks.get();
                self.checks.set(checks + 1);
                Some(if checks < 2 { &self.old } else { &self.new })
            }
            fn get_inbound(
                &mut self,
                _: &FixedInboundHttpRequest,
            ) -> Result<InboundHttpResponse, Self::Error> {
                self.calls += 1;
                Err("must not call")
            }
        }
        let mut changed = Changed {
            old: ExistingInboundScope::Device("fixture-a".into()),
            new: ExistingInboundScope::Device("fixture-b".into()),
            checks: Cell::new(0),
            calls: 0,
        };
        assert_eq!(
            read_inbound(SmsInboundHttpAdapter::from_existing(Some(&mut changed)).as_mut()),
            Err(GatewayReadError::Effect(InboundHttpError::ScopeMismatch))
        );
        assert_eq!(changed.calls, 0);
    }
    #[test]
    fn actual_native_gateway_adapter_decodes_time_without_guessing_local_zone() {
        use crate::sms_gateway_inbound::{read_timestamped_inbound, TimestampedGatewayError};
        use crate::sms_gateway_timestamp::{CivilTime, TimestampError, VerifiedNaiveTimezone};
        struct ReferenceZone;
        impl VerifiedNaiveTimezone for ReferenceZone {
            fn offset_seconds_at(&self, _: CivilTime) -> Option<i32> {
                Some(4 * 3600)
            }
        }
        let mut fake = Fake {
            scope: Some(ExistingInboundScope::Device("fixture".into())),
            response: response(
                200,
                json!({"messages":[
                    row(json!("fixture"),"2026-01-01T04:00:00+04:00"),
                    row(json!("fixture"),"2023-02-29T00:00:00Z"),
                    row(json!("foreign"),"2026-01-01T00:00:00")
                ]}),
            ),
            requests: vec![],
        };
        let got = read_timestamped_inbound(
            SmsInboundHttpAdapter::from_existing(Some(&mut fake)).as_mut(),
            None,
        )
        .unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].received_at, 1767225600.);
        assert_eq!(fake.requests.len(), 1);
        fake.response = response(
            200,
            json!({"messages":[
                row(json!("fixture"),"2026-01-01T04:00:00"), row(json!("fixture"),"2026-01-01T04:00:00+04:00")
            ]}),
        );
        assert_eq!(
            read_timestamped_inbound(
                SmsInboundHttpAdapter::from_existing(Some(&mut fake)).as_mut(),
                None
            ),
            Err(TimestampedGatewayError::TimestampUnavailable(
                TimestampError::TimezoneUnavailable
            ))
        );
        let got = read_timestamped_inbound(
            SmsInboundHttpAdapter::from_existing(Some(&mut fake)).as_mut(),
            Some(&ReferenceZone),
        )
        .unwrap();
        assert_eq!(
            got.iter().map(|r| r.received_at).collect::<Vec<_>>(),
            vec![1767225600., 1767225600.]
        );
        assert_eq!(fake.requests.len(), 3);
        fake.response = response(
            200,
            json!({"messages":[row(json!("fixture"),"2026-01-01T00:00:00.1Z")]}),
        );
        assert_eq!(
            read_timestamped_inbound(
                SmsInboundHttpAdapter::from_existing(Some(&mut fake)).as_mut(),
                Some(&ReferenceZone)
            ),
            Err(TimestampedGatewayError::TimestampUnavailable(
                TimestampError::UnsupportedFormat
            ))
        );
    }
}
