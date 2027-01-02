//! Source-only legacy _accept_admitted incoming-only frame projection.
//! Existing server socket selection is not present in the native voice
//! runtime. This parser establishes neither a trusted host peer nor a
//! prepared call, call ID, route, QA/owner grant, or voice effect.
use crate::named_dot_route::{project_incoming, IncomingPlan, MapInput, RouteError};
use serde_json::Value;
use std::{fmt, io::BufRead};

#[path = "voice_incoming_receive.rs"]
mod incoming_receive;
use incoming_receive::{read_incoming_frame, FrameEnd, FrameReadError, MAX_LINE};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameError {
    InvalidFraming,
    TooLarge,
    Io,
    InvalidJson,
    WrongAction,
    UnsupportedCaller,
}
#[derive(Eq, PartialEq)]
pub(crate) struct ParsedIncomingRequest {
    caller: String,
}
impl fmt::Debug for ParsedIncomingRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ParsedIncomingRequest { caller: <private> }")
    }
}
/// The exact observed one-line receipt only. Newline is excluded from the
/// StreamReader limit; EOF may yield one final incomplete physical line.
/// Neither framing fact is supplied by caller JSON or an admission issuer.
fn parse_incoming_request(line: &[u8], end: FrameEnd) -> Result<ParsedIncomingRequest, FrameError> {
    let payload = match end {
        FrameEnd::Newline => line.strip_suffix(b"\n").ok_or(FrameError::InvalidFraming)?,
        FrameEnd::Eof => line,
    };
    if payload.len() > MAX_LINE {
        return Err(FrameError::TooLarge);
    }
    if payload.contains(&b'\n') {
        return Err(FrameError::InvalidFraming);
    }
    let text = std::str::from_utf8(payload).map_err(|_| FrameError::InvalidJson)?;
    let value: Value = serde_json::from_str(text).map_err(|_| FrameError::InvalidJson)?;
    let obj = value.as_object().ok_or(FrameError::InvalidJson)?;
    // Dedicated legacy incoming socket denies all other actions *before*
    // question/Matrix/Telegram transport and ordinary prepare dispatch.
    if obj.get("action").and_then(Value::as_str) != Some("prepare_incoming") {
        return Err(FrameError::WrongAction);
    }
    // str(request.get("caller_number") or "") for ordinary strings and
    // falsy values. Truthy nonstrings can stringify arbitrary objects or
    // numbers in Python; that is not proven caller identity, so refuse
    // rather than coercing them into an apparent telephone number.
    let caller = match obj.get("caller_number") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) if n.as_f64() == Some(0.) => String::new(),
        Some(Value::Array(a)) if a.is_empty() => String::new(),
        Some(Value::Object(o)) if o.is_empty() => String::new(),
        _ => return Err(FrameError::UnsupportedCaller),
    };
    // Ignore all request fields other than action/caller_number, including
    // claimed host_route_admitted, owner mode, QA and prepared call IDs.
    Ok(ParsedIncomingRequest { caller })
}
/// Decode a single line already observed by the existing host-only listener.
/// The string is a request field, not evidence of host, owner or call
/// admission; the original callback retains all authority and routing.
pub fn decode_observed_incoming_caller(line: &[u8]) -> Result<String, FrameError> {
    let end = if line.ends_with(b"\n") {
        FrameEnd::Newline
    } else {
        FrameEnd::Eof
    };
    parse_incoming_request(line, end).map(|request| request.caller)
}

/// Consume the actual private transport's first complete or EOF-ended line.
/// Neither framing nor host admission is accepted from request JSON. On
/// failure the transport must close without preparing or dispatching a call.
pub(crate) fn read_incoming_request(
    reader: &mut impl BufRead,
) -> Result<ParsedIncomingRequest, FrameError> {
    let frame = read_incoming_frame(reader).map_err(|error| match error {
        FrameReadError::TooLarge => FrameError::TooLarge,
        FrameReadError::Io => FrameError::Io,
    })?;
    parse_incoming_request(&frame.bytes, frame.end)
}

impl ParsedIncomingRequest {
    /// Host-only condition is a separate projected server binding fact, not
    /// taken from request bytes. The returned pure plan still has explicit
    /// MissingActualHostAdmission and cannot launch or serialize success.
    pub(crate) fn project_route(
        &self,
        expected: &str,
        projected_host_only: bool,
        map: MapInput<'_>,
        roster: &str,
        primary: Option<&str>,
    ) -> Result<IncomingPlan, RouteError> {
        project_incoming(
            &self.caller,
            expected,
            projected_host_only,
            map,
            roster,
            primary,
        )
    }
}
#[cfg(test)]
#[path = "voice_incoming_frame_tests.rs"]
mod tests;
