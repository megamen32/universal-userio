//! Matrix room-history read over the existing runtime homeserver/token and
//! already-admitted same-room sync receipt. This is the fixed ordinary
//! message gap request only; no sync/login/ACK/write or arbitrary request API.
use serde_json::{json, Value};
use std::io::Read;
use std::time::Duration;
use userio_core::matrix_bound_gap::{ExistingMatrixRoomGapClient, ExistingRoomGap, FixedGapRead};

#[derive(Debug, PartialEq, Eq)]
pub enum MatrixHttpError {
    InvalidConfig,
    ScopeMismatch,
    RedirectRefused,
    HttpStatus(u16),
    Transport,
    InvalidJson,
    InvalidPage,
    InvalidDecodedEvent,
}

// Runtime-owned existing configuration; not deserialized from tool/request
// input. Never debug-print or expose the bearer.
pub struct ExistingMatrixReadConfig {
    pub homeserver: String,
    pub token: String,
}

struct MatrixHttpRequest {
    url: String,
    timeout: Duration,
}
struct MatrixHttpResponse {
    status: u16,
    body: Vec<u8>,
}
trait MatrixGapRunner {
    fn fetch(
        &mut self,
        req: &MatrixHttpRequest,
        token: &str,
    ) -> Result<MatrixHttpResponse, MatrixHttpError>;
}
struct UreqGapRunner;
impl MatrixGapRunner for UreqGapRunner {
    fn fetch(
        &mut self,
        req: &MatrixHttpRequest,
        token: &str,
    ) -> Result<MatrixHttpResponse, MatrixHttpError> {
        // Like the existing Matrix redirect-rejecting opener, never forward
        // a bearer across redirect. One new agent, one fixed read call.
        let agent = ureq::AgentBuilder::new()
            .timeout(req.timeout)
            .redirects(0)
            .build();
        let response = match agent
            .get(&req.url)
            .set("Authorization", &format!("Bearer {token}"))
            .call()
        {
            Ok(resp) => resp,
            Err(ureq::Error::Status(_, resp)) => resp,
            Err(ureq::Error::Transport(_)) => return Err(MatrixHttpError::Transport),
        };
        let status = response.status();
        if (300..400).contains(&status) {
            return Err(MatrixHttpError::RedirectRefused);
        }
        if !(200..300).contains(&status) {
            return Err(MatrixHttpError::HttpStatus(status));
        }
        let mut body = Vec::new();
        response
            .into_reader()
            .read_to_end(&mut body)
            .map_err(|_| MatrixHttpError::Transport)?;
        Ok(MatrixHttpResponse { status, body })
    }
}

// Match urllib.parse.quote(..., safe='') and urlencode quote_plus behavior.
fn encode(value: &str, plus: bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else if plus && b == b' ' {
            out.push('+');
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(b >> 4)]));
            out.push(char::from(HEX[usize::from(b & 15)]));
        }
    }
    out
}

pub struct MatrixGapHttpClient {
    homeserver: String,
    token: String,
    admitted: ExistingRoomGap,
    runner: Box<dyn MatrixGapRunner>,
}
impl MatrixGapHttpClient {
    /// Called only with existing runtime-owned config and the authorized
    /// receipt. This does not open a session or make a provider request.
    pub fn from_existing_config(
        config: ExistingMatrixReadConfig,
        admitted: ExistingRoomGap,
    ) -> Result<Self, MatrixHttpError> {
        Self::with_runner(config, admitted, Box::new(UreqGapRunner))
    }
    fn with_runner(
        config: ExistingMatrixReadConfig,
        admitted: ExistingRoomGap,
        runner: Box<dyn MatrixGapRunner>,
    ) -> Result<Self, MatrixHttpError> {
        let origin =
            url::Url::parse(&config.homeserver).map_err(|_| MatrixHttpError::InvalidConfig)?;
        if !matches!(origin.scheme(), "http" | "https")
            || !origin.has_host()
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
            || config.token.is_empty()
            || config.token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
            || admitted.account_ref.is_empty()
            || admitted.room_id.is_empty()
            || admitted.peer_id.is_empty()
            || admitted.own_sender.is_empty()
            || admitted.prior_sync_bound.is_empty()
        {
            return Err(MatrixHttpError::InvalidConfig);
        }
        Ok(Self {
            homeserver: config.homeserver.trim_end_matches('/').to_owned(),
            token: config.token,
            admitted,
            runner,
        })
    }
}
impl ExistingMatrixRoomGapClient for MatrixGapHttpClient {
    type Error = MatrixHttpError;
    fn admitted_gap(&self) -> Option<&ExistingRoomGap> {
        Some(&self.admitted)
    }
    fn ordinary_gap_page(&mut self, request: &FixedGapRead) -> Result<Value, Self::Error> {
        if request.room_id() != self.admitted.room_id.as_str()
            || request.to() != self.admitted.prior_sync_bound.as_str()
        {
            return Err(MatrixHttpError::ScopeMismatch);
        }
        // Only fixed path and query fields from existing typed gap request.
        let filter = json!({"types":[request.filter_event_type()]}).to_string();
        let url = format!(
            "{}/_matrix/client/v3/rooms/{}/messages?from={}&to={}&dir={}&limit={}&filter={}",
            self.homeserver,
            encode(request.room_id(), false),
            encode(request.from(), true),
            encode(request.to(), true),
            request.direction(),
            request.limit(),
            encode(&filter, true)
        );
        let req = MatrixHttpRequest {
            url,
            timeout: Duration::from_secs_f64(request.timeout_seconds()),
        };
        let response = self.runner.fetch(&req, &self.token)?;
        if (300..400).contains(&response.status) {
            return Err(MatrixHttpError::RedirectRefused);
        }
        if !(200..300).contains(&response.status) {
            return Err(MatrixHttpError::HttpStatus(response.status));
        }
        let page: Value =
            serde_json::from_slice(&response.body).map_err(|_| MatrixHttpError::InvalidJson)?;
        decode_page(page)
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}
fn optional_text(v: &Value) -> Result<Value, MatrixHttpError> {
    if !truthy(v) {
        return Ok(Value::Null);
    }
    v.as_str()
        .map(|s| json!(s))
        .ok_or(MatrixHttpError::InvalidDecodedEvent)
}
fn float_timestamp(v: &Value) -> Option<f64> {
    if !truthy(v) {
        return Some(0.);
    }
    let result = match v {
        Value::Bool(v) => Some(if *v { 1. } else { 0. }),
        Value::Number(v) => v.as_f64(),
        Value::String(s) => {
            let s = s.trim_matches(char::is_whitespace);
            let bytes = s.as_bytes();
            if bytes.iter().enumerate().any(|(i, b)| {
                *b == b'_'
                    && !(i > 0
                        && i + 1 < bytes.len()
                        && bytes[i - 1].is_ascii_digit()
                        && bytes[i + 1].is_ascii_digit())
            }) {
                return None;
            }
            s.replace('_', "").parse::<f64>().ok()
        }
        _ => None,
    };
    result.filter(|n| n.is_finite())
}
fn object_or_empty(v: &Value) -> Option<serde_json::Map<String, Value>> {
    if !truthy(v) {
        Some(serde_json::Map::new())
    } else {
        v.as_object().cloned()
    }
}
fn decode_event(event: &Value) -> Result<Value, MatrixHttpError> {
    if !event.is_object() {
        return Ok(Value::Null);
    }
    let mut row = json!({"event_id":optional_text(&event["event_id"])?,
        "sender":optional_text(&event["sender"])?,"timestamp_ms":null,
        "timestamp_invalid":false,"kind":"other_event","body":null,"original":null});
    if event["type"] != "m.room.message" {
        return Ok(row);
    }
    match float_timestamp(&event["origin_server_ts"]) {
        Some(stamp) => row["timestamp_ms"] = json!(stamp),
        None => row["timestamp_invalid"] = json!(true),
    }
    let Some(content) = object_or_empty(&event["content"]) else {
        row["kind"] = json!("invalid_message");
        return Ok(row);
    };
    let Some(relates) = object_or_empty(content.get("m.relates_to").unwrap_or(&Value::Null)) else {
        row["kind"] = json!("invalid_message");
        return Ok(row);
    };
    if relates.get("rel_type").and_then(Value::as_str) == Some("m.replace") {
        let Some(new) = object_or_empty(content.get("m.new_content").unwrap_or(&Value::Null))
        else {
            row["kind"] = json!("invalid_message");
            return Ok(row);
        };
        row["kind"] = json!("replacement");
        row["body"] = json!(new.get("body").and_then(Value::as_str));
        row["original"] = json!(relates.get("event_id").and_then(Value::as_str));
    } else if content.get("msgtype").and_then(Value::as_str) == Some("m.text") {
        row["kind"] = json!("text");
        row["body"] = json!(content.get("body").and_then(Value::as_str));
    } else {
        row["kind"] = json!("other_message");
    }
    Ok(row)
}

fn decode_page(page: Value) -> Result<Value, MatrixHttpError> {
    let chunk = page
        .get("chunk")
        .and_then(Value::as_array)
        .ok_or(MatrixHttpError::InvalidPage)?;
    let end = match page.get("end") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(end)) => json!(end),
        _ => return Err(MatrixHttpError::InvalidPage),
    };
    let slots = chunk
        .iter()
        .map(decode_event)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"chunk":slots,"end":end}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};
    use userio_core::matrix_bound_gap::{read_bound_room_gap, BoundGapReadError, ExistingGapClock};

    struct Clock;
    impl ExistingGapClock for Clock {
        fn remaining_seconds(&mut self) -> Option<f64> {
            Some(45.)
        }
    }
    type Trace = Rc<RefCell<Vec<(String, Duration)>>>;
    struct FakeRunner {
        responses: VecDeque<MatrixHttpResponse>,
        trace: Trace,
    }
    impl MatrixGapRunner for FakeRunner {
        fn fetch(
            &mut self,
            req: &MatrixHttpRequest,
            token: &str,
        ) -> Result<MatrixHttpResponse, MatrixHttpError> {
            assert_eq!(token, "fictional");
            self.trace.borrow_mut().push((req.url.clone(), req.timeout));
            self.responses.pop_front().ok_or(MatrixHttpError::Transport)
        }
    }
    fn event(id: &str, body: &str) -> Value {
        json!({"event_id":id,"sender":"fixture-sender","type":"m.room.message",
               "origin_server_ts":1000,"content":{"msgtype":"m.text","body":body}})
    }
    fn admission() -> ExistingRoomGap {
        ExistingRoomGap {
            account_ref: "fixture-account".into(),
            room_id: "!fixture:example.invalid".into(),
            peer_id: "fixture-peer".into(),
            own_sender: "fixture-own".into(),
            include_own: false,
            start: Some("start /?~".into()),
            prior_sync_bound: "previous".into(),
            remaining_limit: 4,
            timeline_slots: vec![decode_event(&event("$3", "three")).unwrap()],
        }
    }
    fn fixture(responses: Vec<MatrixHttpResponse>) -> (MatrixGapHttpClient, Trace) {
        let trace = Rc::new(RefCell::new(Vec::new()));
        let runner = FakeRunner {
            responses: responses.into(),
            trace: trace.clone(),
        };
        let client = MatrixGapHttpClient::with_runner(
            ExistingMatrixReadConfig {
                homeserver: "https://fixture.invalid/base/".into(),
                token: "fictional".into(),
            },
            admission(),
            Box::new(runner),
        )
        .unwrap();
        (client, trace)
    }
    fn response(status: u16, value: Value) -> MatrixHttpResponse {
        MatrixHttpResponse {
            status,
            body: serde_json::to_vec(&value).unwrap(),
        }
    }

    #[test]
    fn actual_fixed_http_adapter_and_existing_room_projection() {
        let (mut client, trace) = fixture(vec![
            response(200, json!({"chunk":[event("$2","two")],"end":"middle"})),
            response(200, json!({"chunk":[],"end":"first"})),
            response(200, json!({"chunk":[event("$1","one")],"end":"previous"})),
        ]);
        let mut calls = 0;
        let got = read_bound_room_gap(Some(&mut client), Some(&mut Clock), &mut calls).unwrap();
        assert_eq!(calls, 3);
        assert_eq!(
            got["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["body"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["one", "two", "three"]
        );
        let traces = trace.borrow();
        assert_eq!(traces.len(), 3);
        let expected="https://fixture.invalid/base/_matrix/client/v3/rooms/%21fixture%3Aexample.invalid/messages?from=start+%2F%3F~&to=previous&dir=b&limit=4&filter=%7B%22types%22%3A%5B%22m.room.message%22%5D%7D";
        assert_eq!(traces[0].0, expected);
        assert_eq!(traces[0].1, Duration::from_secs(10));
        assert!(traces[1].0.contains("?from=middle&"));
        assert!(traces[2].0.contains("?from=first&"));
    }

    #[test]
    fn redirect_status_nonjson_and_bad_page_refuse_without_retry() {
        for (resp, error) in [
            (response(302, json!({})), MatrixHttpError::RedirectRefused),
            (response(401, json!({})), MatrixHttpError::HttpStatus(401)),
            (
                MatrixHttpResponse {
                    status: 200,
                    body: b"invalid-json".to_vec(),
                },
                MatrixHttpError::InvalidJson,
            ),
            (
                response(200, json!({"chunk":"broken"})),
                MatrixHttpError::InvalidPage,
            ),
        ] {
            let (mut client, trace) = fixture(vec![resp]);
            assert_eq!(
                read_bound_room_gap(Some(&mut client), Some(&mut Clock), &mut 0),
                Err(BoundGapReadError::Transport(error))
            );
            assert_eq!(trace.borrow().len(), 1);
        }
    }

    #[test]
    fn ordinary_raw_codec_matches_legacy_deferred_and_null_slots() {
        assert_eq!(decode_event(&Value::Null).unwrap(), Value::Null);
        let mut ev = event("$fixture", "text");
        ev["origin_server_ts"] = json!("1_000");
        assert_eq!(
            decode_event(&ev).unwrap(),
            json!({
                "event_id":"$fixture","sender":"fixture-sender","timestamp_ms":1000.0,
                "timestamp_invalid":false,"kind":"text","body":"text","original":null
            })
        );
        ev["origin_server_ts"] = json!("invalid");
        ev["content"] = json!([1]);
        let bad = decode_event(&ev).unwrap();
        assert_eq!(bad["timestamp_invalid"], true);
        assert_eq!(bad["kind"], "invalid_message");
        ev["event_id"] = json!(true);
        assert_eq!(decode_event(&ev), Err(MatrixHttpError::InvalidDecodedEvent));
    }
}
