//! Fixed, read-only SMS gateway effect contract and pure inbound row decoding.
//! An existing authorized transport must bind its scope. No endpoint, token,
//! account resolution, network implementation, sends or acknowledgements here.
use serde_json::{json, Value};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExistingInboundScope {
    /// Explicit existing gateway-account scope, never an implicit default.
    GatewayAccount,
    Device(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InboundRequest {
    scope: ExistingInboundScope,
}

impl InboundRequest {
    pub fn method(&self) -> &'static str {
        "GET"
    }
    pub fn path(&self) -> &'static str {
        "/v1/inbound"
    }
    pub fn timeout_seconds(&self) -> u64 {
        8
    }
    pub fn accepted_statuses(&self) -> [u16; 2] {
        [200, 202]
    }
    pub fn device_id(&self) -> Option<&str> {
        match &self.scope {
            ExistingInboundScope::GatewayAccount => None,
            ExistingInboundScope::Device(device) => Some(device),
        }
    }
}

/// Implement only atop an already-admitted gateway transport. No request JSON
/// may choose scope. None explicitly refuses before any transport call.
pub trait BoundSmsInboundTransport {
    type Error;
    fn admitted_scope(&self) -> Option<&ExistingInboundScope>;
    fn fetch_inbound(&mut self, request: &InboundRequest) -> Result<Value, Self::Error>;
}

#[derive(Clone, Debug, PartialEq)]
pub struct InboundCandidate {
    pub message_id: String,
    pub sender: String,
    pub body: String,
    /// Uninterpreted provider ISO text. The legacy adapter accepts naive
    /// timestamps in the local timezone. Do not invent UTC or discard these
    /// candidates before an equivalent native timestamp codec is verified.
    pub received_at_raw: String,
    pub device_id: Value,
}

#[derive(Debug, PartialEq)]
pub enum GatewayReadError<E> {
    Unbound,
    Effect(E),
    InvalidResponse,
    UnverifiedDeviceIdentity,
}

fn nonblank_string(value: &Value) -> Option<&str> {
    // Python str.strip includes C0 separators U+001C through U+001F beyond
    // Unicode White_Space. Keep original strings, do not trim labels/body.
    value.as_str().filter(|s| {
        s.chars()
            .any(|c| !c.is_whitespace() && !matches!(c, '\u{1c}'..='\u{1f}'))
    })
}

fn candidate(row: &Value) -> Option<InboundCandidate> {
    let v = row.as_object()?;
    Some(InboundCandidate {
        message_id: nonblank_string(v.get("id")?)?.to_owned(),
        sender: nonblank_string(v.get("from")?)?.to_owned(),
        body: nonblank_string(v.get("body")?)?.to_owned(),
        received_at_raw: nonblank_string(v.get("receivedAt")?)?.to_owned(),
        device_id: v.get("device_id").cloned().unwrap_or(Value::Null),
    })
}

/// The native runtime may consume these typed, selected rows only through its
/// admitted port. The final timestamp codec/SDK delivery is deliberately not
/// activated. A device scope refuses non-string identities rather than
/// guessing Python's general object stringification.
pub fn read_inbound<T: BoundSmsInboundTransport>(
    transport: Option<&mut T>,
) -> Result<Vec<InboundCandidate>, GatewayReadError<T::Error>> {
    let port = transport.ok_or(GatewayReadError::Unbound)?;
    let scope = port
        .admitted_scope()
        .cloned()
        .ok_or(GatewayReadError::Unbound)?;
    if matches!(&scope,ExistingInboundScope::Device(id) if id.is_empty()) {
        return Err(GatewayReadError::Unbound);
    }
    let request = InboundRequest { scope };
    let response = port
        .fetch_inbound(&request)
        .map_err(GatewayReadError::Effect)?;
    let rows = response
        .get("messages")
        .and_then(Value::as_array)
        .ok_or(GatewayReadError::InvalidResponse)?;
    let mut result = Vec::new();
    for row in rows.iter().filter_map(candidate) {
        if let Some(device) = request.device_id() {
            match &row.device_id {
                Value::String(id) if id == device => {}
                Value::String(_) | Value::Null => continue,
                _ => return Err(GatewayReadError::UnverifiedDeviceIdentity),
            }
        }
        result.push(row);
    }
    Ok(result)
}

/// Fully timestamp-decoded candidate for the native SDK path. Identity and
/// device scope still belong to the immediately preceding scoped read.
#[derive(Clone, Debug, PartialEq)]
pub struct TimestampedInboundCandidate {
    pub candidate: InboundCandidate,
    pub received_at: f64,
}

#[derive(Debug, PartialEq)]
pub enum TimestampedGatewayError<E> {
    Gateway(GatewayReadError<E>),
    TimestampUnavailable(crate::sms_gateway_timestamp::TimestampError),
}

/// One existing bound read, then timestamp decoding. Known invalid dates
/// follow the Python gateway's ValueError skip. Unsupported syntax or missing
/// verified naive timezone instead makes the read unavailable: no silent
/// fallback or partially decoded message history is returned.
pub fn read_timestamped_inbound<T: BoundSmsInboundTransport>(
    transport: Option<&mut T>,
    timezone: Option<&dyn crate::sms_gateway_timestamp::VerifiedNaiveTimezone>,
) -> Result<Vec<TimestampedInboundCandidate>, TimestampedGatewayError<T::Error>> {
    use crate::sms_gateway_timestamp::{decode_timestamp, TimestampError};
    let rows = read_inbound(transport).map_err(TimestampedGatewayError::Gateway)?;
    let mut result = Vec::new();
    for candidate in rows {
        match decode_timestamp(&candidate.received_at_raw, timezone) {
            Ok(received_at) => result.push(TimestampedInboundCandidate {
                candidate,
                received_at,
            }),
            Err(TimestampError::InvalidTimestamp) => continue,
            Err(error) => return Err(TimestampedGatewayError::TimestampUnavailable(error)),
        }
    }
    Ok(result)
}

/// Legacy gateway already owns the authenticated request, device filtering,
/// and timestamp compatibility. Return only indices of structurally valid
/// rows from its decoded response; no device identity or time is synthesized.
pub(crate) fn decode_inbound(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["messages"]) {
        return Err("invalid_request");
    }
    let rows = input["messages"].as_array().ok_or("invalid_request")?;
    let indices: Vec<_> = rows
        .iter()
        .enumerate()
        .filter_map(|(index, row)| candidate(row).map(|_| index))
        .collect();
    Ok(json!({"indices":indices}))
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fake {
        scope: Option<ExistingInboundScope>,
        response: Result<Value, &'static str>,
        requests: Vec<InboundRequest>,
    }
    impl BoundSmsInboundTransport for Fake {
        type Error = &'static str;
        fn admitted_scope(&self) -> Option<&ExistingInboundScope> {
            self.scope.as_ref()
        }
        fn fetch_inbound(&mut self, request: &InboundRequest) -> Result<Value, Self::Error> {
            self.requests.push(request.clone());
            self.response.clone()
        }
    }
    fn row(id: &str, device_id: Value, body: &str) -> Value {
        json!({"id":id,"from":"fixture-sender","body":body,
               "receivedAt":"2026-01-01T00:00:00","device_id":device_id})
    }
    #[test]
    fn one_fixed_request_and_scope_correct_candidates() {
        let mut fake = Fake {
            scope: Some(ExistingInboundScope::Device("fixture device".into())),
            response: Ok(
                json!({"messages":[row("one",json!("fixture device")," body "),
                row("foreign",json!("other"),"body"),row("blank",json!("fixture device"),"\u{1c}"),
                null]}),
            ),
            requests: vec![],
        };
        let rows = read_inbound(Some(&mut fake)).unwrap();
        assert_eq!(fake.requests.len(), 1);
        let req = &fake.requests[0];
        assert_eq!(
            (
                req.method(),
                req.path(),
                req.timeout_seconds(),
                req.accepted_statuses(),
                req.device_id()
            ),
            ("GET", "/v1/inbound", 8, [200, 202], Some("fixture device"))
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].message_id, "one");
        assert_eq!(rows[0].body, " body ");
        assert_eq!(rows[0].received_at_raw, "2026-01-01T00:00:00");
    }
    #[test]
    fn unbound_no_effect_and_transport_failure_preserved() {
        let mut fake = Fake {
            scope: None,
            response: Err("fixture error"),
            requests: vec![],
        };
        assert_eq!(read_inbound::<Fake>(None), Err(GatewayReadError::Unbound));
        assert_eq!(
            read_inbound(Some(&mut fake)),
            Err(GatewayReadError::Unbound)
        );
        assert!(fake.requests.is_empty());
        fake.scope = Some(ExistingInboundScope::GatewayAccount);
        assert_eq!(
            read_inbound(Some(&mut fake)),
            Err(GatewayReadError::Effect("fixture error"))
        );
        assert_eq!(fake.requests.len(), 1);
        assert_eq!(fake.requests[0].device_id(), None);
        fake.response = Ok(json!({}));
        assert_eq!(
            read_inbound(Some(&mut fake)),
            Err(GatewayReadError::InvalidResponse)
        );
        fake.scope = Some(ExistingInboundScope::Device("1".into()));
        fake.response = Ok(json!({"messages":[row("a",json!(1),"body")]}));
        assert_eq!(
            read_inbound(Some(&mut fake)),
            Err(GatewayReadError::UnverifiedDeviceIdentity)
        );
    }
    #[test]
    fn command_exact_structural_selection_and_python_whitespace() {
        let request = json!({"version":1,"request_id":"fixture","operation":"adapter.sms.decode_inbound",
            "input":{"messages":[row("a",json!("fixture"),"body"),row("b",json!("fixture"),"\u{1f}"),
                null,{"id":true,"from":"x","body":"x","receivedAt":"x"},row("c",Value::Null,"☃")]}});
        assert_eq!(
            crate::command::execute_pure(&request),
            json!({"version":1,"request_id":"fixture","ok":true,"result":{"indices":[0,4]}})
        );
    }
}
