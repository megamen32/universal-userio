//! Matrix room-history read over the existing runtime homeserver/token and
//! already-admitted same-room sync receipt. This is the fixed ordinary
//! message gap request only; no sync/login/ACK/write or arbitrary request API.
use serde_json::{json, Value};
use std::io::Read;
use std::time::{Duration, Instant};
use userio_core::matrix_bound_gap::{
    read_bound_room_gap_events, ExistingGapClock, ExistingMatrixRoomGapClient, ExistingRoomGap,
    FixedGapRead,
};

const MAX_MATRIX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_MATRIX_CURSOR_BYTES: usize = 64 * 1024;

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

pub(super) struct MatrixHttpRequest {
    pub(super) url: String,
    pub(super) timeout: Duration,
}
pub(super) struct MatrixHttpResponse {
    pub(super) status: u16,
    pub(super) body: Vec<u8>,
}
pub(super) trait MatrixGapRunner {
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
            .take(MAX_MATRIX_RESPONSE_BYTES as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|_| MatrixHttpError::Transport)?;
        if body.len() > MAX_MATRIX_RESPONSE_BYTES {
            return Err(MatrixHttpError::InvalidPage);
        }
        Ok(MatrixHttpResponse { status, body })
    }
}

// Match urllib.parse.quote(..., safe='') and urlencode quote_plus behavior.
pub(super) fn encode(value: &str, plus: bool) -> String {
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
    raw_host_pages: bool,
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
    pub(super) fn with_runner(
        config: ExistingMatrixReadConfig,
        admitted: ExistingRoomGap,
        runner: Box<dyn MatrixGapRunner>,
    ) -> Result<Self, MatrixHttpError> {
        let origin =
            url::Url::parse(&config.homeserver).map_err(|_| MatrixHttpError::InvalidConfig)?;
        if !super::http_endpoint_shape::valid_read_endpoint(&origin)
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
            raw_host_pages: false,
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
        if self.raw_host_pages {
            validate_raw_page(page)
        } else {
            decode_page(page)
        }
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

fn validate_raw_page(page: Value) -> Result<Value, MatrixHttpError> {
    let chunk = page
        .get("chunk")
        .and_then(Value::as_array)
        .ok_or(MatrixHttpError::InvalidPage)?;
    let end = match page.get("end") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(end)) if end.len() <= MAX_MATRIX_CURSOR_BYTES => json!(end),
        _ => return Err(MatrixHttpError::InvalidPage),
    };
    Ok(json!({"chunk":chunk,"end":end}))
}

struct HostGapClock(Instant);
impl ExistingGapClock for HostGapClock {
    fn remaining_seconds(&mut self) -> Option<f64> {
        Some(
            self.0
                .saturating_duration_since(Instant::now())
                .as_secs_f64(),
        )
    }
}

/// Existing selected MatrixReader sync receipt's limited room traversal.
/// Retain raw event slots for its existing complete-room projection and
/// cursor custody. No arbitrary room outside the selected configured set.
pub fn read_host_gap(
    config: ExistingMatrixReadConfig,
    room_ids: Vec<String>,
    admitted: ExistingRoomGap,
    prior_calls: usize,
    remaining_seconds: f64,
) -> Result<Value, MatrixHttpError> {
    read_host_gap_with_runner(
        config,
        room_ids,
        admitted,
        prior_calls,
        remaining_seconds,
        Box::new(UreqGapRunner),
    )
}

fn read_host_gap_with_runner(
    config: ExistingMatrixReadConfig,
    room_ids: Vec<String>,
    admitted: ExistingRoomGap,
    prior_calls: usize,
    remaining_seconds: f64,
    runner: Box<dyn MatrixGapRunner>,
) -> Result<Value, MatrixHttpError> {
    if !room_ids
        .iter()
        .any(|id| id == "*" || id == &admitted.room_id)
        || admitted.peer_id != admitted.room_id
        || !admitted.timeline_slots.is_empty()
        || admitted
            .start
            .as_ref()
            .map_or(true, |s| s.is_empty() || s.len() > MAX_MATRIX_CURSOR_BYTES)
        || admitted.prior_sync_bound.len() > MAX_MATRIX_CURSOR_BYTES
        || prior_calls >= 64
        || !(0.0 < remaining_seconds && remaining_seconds <= 45.0)
    {
        return Err(MatrixHttpError::ScopeMismatch);
    }
    let room_id = admitted.room_id.clone();
    let stop = admitted.prior_sync_bound.clone();
    let deadline = Instant::now() + Duration::from_secs_f64(remaining_seconds);
    let mut clock = HostGapClock(deadline);
    let mut client = MatrixGapHttpClient::with_runner(config, admitted, runner)?;
    client.raw_host_pages = true;
    let mut calls = prior_calls;
    let events = read_bound_room_gap_events(Some(&mut client), Some(&mut clock), &mut calls)
        .map_err(|_| MatrixHttpError::InvalidPage)?;
    Ok(json!({"room_id":room_id,"stop":stop,"events":events,"calls":calls}))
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

/// Existing MatrixReader binding: configured joined room selection and prior
/// cursor supplied by the existing runtime, never by a generic HTTP caller.
pub struct ExistingMatrixSyncScope {
    pub room_ids: Vec<String>,
    pub prior_sync: Option<String>,
}

/// The exact admitted ordinary timeline in provider room order. It retains
/// the limited marker for the caller's existing bounded gap composition.
#[derive(Debug, PartialEq)]
pub struct MatrixSyncTimeline {
    pub room_id: String,
    pub limited: bool,
    pub prev_batch: Option<String>,
    pub events: Vec<Value>,
}

#[derive(Debug, PartialEq)]
pub struct MatrixSyncReceipt {
    pub next_batch: String,
    pub timelines: Vec<MatrixSyncTimeline>,
}

#[derive(serde::Deserialize)]
struct SyncEnvelope {
    next_batch: String,
    #[serde(default)]
    rooms: SyncRooms,
}

#[derive(Default, serde::Deserialize)]
struct SyncRooms {
    #[serde(default, deserialize_with = "ordered_join")]
    join: Vec<(String, Value)>,
}

// JSON object ordering matters for MatrixReader.poll's batch limits and
// output. serde_json::Value alone would sort the room IDs. Duplicate room
// IDs retain their first position and last value, as Python dict does.
fn ordered_join<'de, D>(de: D) -> Result<Vec<(String, Value)>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{MapAccess, Visitor};
    struct Ordered;
    impl<'de> Visitor<'de> for Ordered {
        type Value = Vec<(String, Value)>;
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("a joined rooms object")
        }
        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut rows = Vec::new();
            let mut indices = std::collections::HashMap::<String, usize>::new();
            while let Some((id, value)) = map.next_entry::<String, Value>()? {
                if let Some(index) = indices.get(&id) {
                    rows[*index] = (id, value);
                } else {
                    indices.insert(id.clone(), rows.len());
                    rows.push((id, value));
                }
            }
            Ok(rows)
        }
    }
    de.deserialize_map(Ordered)
}

fn decode_sync(
    bytes: &[u8],
    scope: &ExistingMatrixSyncScope,
) -> Result<MatrixSyncReceipt, MatrixHttpError> {
    decode_sync_with(bytes, scope, decode_event)
}

fn decode_sync_with(
    bytes: &[u8],
    scope: &ExistingMatrixSyncScope,
    decode: impl Fn(&Value) -> Result<Value, MatrixHttpError>,
) -> Result<MatrixSyncReceipt, MatrixHttpError> {
    let envelope: SyncEnvelope = serde_json::from_slice(bytes).map_err(|error| {
        if error.is_data() {
            MatrixHttpError::InvalidPage
        } else {
            MatrixHttpError::InvalidJson
        }
    })?;
    if envelope.next_batch.len() > MAX_MATRIX_CURSOR_BYTES {
        return Err(MatrixHttpError::InvalidPage);
    }
    let mut timelines = Vec::new();
    if scope.prior_sync.is_none() {
        return Ok(MatrixSyncReceipt {
            next_batch: envelope.next_batch,
            timelines,
        });
    }
    for (room_id, room) in envelope.rooms.join {
        if !scope.room_ids.iter().any(|id| id == "*" || id == &room_id) || !room.is_object() {
            continue;
        }
        let empty = json!({});
        let timeline = room.get("timeline").unwrap_or(&empty);
        if !timeline.is_object() {
            return Err(MatrixHttpError::InvalidPage);
        }
        let empty_events = Vec::new();
        let raw_events = match timeline.get("events") {
            None => &empty_events,
            Some(Value::Array(events)) => events,
            _ => return Err(MatrixHttpError::InvalidPage),
        };
        let limited = timeline.get("limited").and_then(Value::as_bool) == Some(true)
            && scope
                .prior_sync
                .as_ref()
                .is_some_and(|cursor| !cursor.is_empty());
        // Missing or malformed prev_batch is retained as None for the
        // existing bounded gap's MissingHistoryToken error.
        let prev_batch = timeline
            .get("prev_batch")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let events = raw_events
            .iter()
            .map(&decode)
            .collect::<Result<Vec<_>, _>>()?;
        timelines.push(MatrixSyncTimeline {
            room_id,
            limited,
            prev_batch,
            events,
        });
    }
    Ok(MatrixSyncReceipt {
        next_batch: envelope.next_batch,
        timelines,
    })
}

/// Fixed MatrixReader sync I/O with the existing homeserver/token and room
/// selection. No cursor commits, new room access, session setup, or writes.
pub struct MatrixSyncHttpClient {
    homeserver: String,
    token: String,
    scope: ExistingMatrixSyncScope,
    runner: Box<dyn MatrixGapRunner>,
}
impl MatrixSyncHttpClient {
    pub fn from_existing_config(
        config: ExistingMatrixReadConfig,
        scope: ExistingMatrixSyncScope,
    ) -> Result<Self, MatrixHttpError> {
        Self::with_runner(config, scope, Box::new(UreqGapRunner))
    }
    pub(super) fn with_runner(
        config: ExistingMatrixReadConfig,
        scope: ExistingMatrixSyncScope,
        runner: Box<dyn MatrixGapRunner>,
    ) -> Result<Self, MatrixHttpError> {
        let origin =
            url::Url::parse(&config.homeserver).map_err(|_| MatrixHttpError::InvalidConfig)?;
        if !super::http_endpoint_shape::valid_read_endpoint(&origin)
            || config.token.is_empty()
            || config.token.bytes().any(|b| matches!(b, b'\r' | b'\n'))
            || scope.room_ids.is_empty()
        {
            return Err(MatrixHttpError::InvalidConfig);
        }
        Ok(Self {
            homeserver: config.homeserver.trim_end_matches('/').to_owned(),
            token: config.token,
            scope,
            runner,
        })
    }

    /// One actual sync read; only the selected ordinary timelines and
    /// receipt are returned. The existing poll caller owns gap composition
    /// and must not commit next_batch until every room completes.
    pub fn read(&mut self) -> Result<MatrixSyncReceipt, MatrixHttpError> {
        let bytes = self.read_response()?;
        decode_sync(&bytes, &self.scope)
    }

    /// Keep selected rooms in provider order and their raw event slots for
    /// the existing host's gap/normalization and final cursor custody.
    pub fn read_host_timelines(&mut self) -> Result<MatrixSyncReceipt, MatrixHttpError> {
        let bytes = self.read_response()?;
        decode_sync_with(&bytes, &self.scope, |event| Ok(event.clone()))
    }

    fn read_response(&mut self) -> Result<Vec<u8>, MatrixHttpError> {
        let mut url = format!("{}/_matrix/client/v3/sync?timeout=0", self.homeserver);
        if let Some(cursor) = self.scope.prior_sync.as_ref().filter(|s| !s.is_empty()) {
            if cursor.len() > MAX_MATRIX_CURSOR_BYTES {
                return Err(MatrixHttpError::InvalidPage);
            }
            url.push_str("&since=");
            url.push_str(&encode(cursor, true));
        }
        let req = MatrixHttpRequest {
            url,
            timeout: Duration::from_secs(30),
        };
        let response = self.runner.fetch(&req, &self.token)?;
        if (300..400).contains(&response.status) {
            return Err(MatrixHttpError::RedirectRefused);
        }
        if !(200..300).contains(&response.status) {
            return Err(MatrixHttpError::HttpStatus(response.status));
        }
        if response.body.len() > MAX_MATRIX_RESPONSE_BYTES {
            return Err(MatrixHttpError::InvalidPage);
        }
        Ok(response.body)
    }
}

#[cfg(test)]
#[path = "matrix_gap_tests.rs"]
mod tests;
