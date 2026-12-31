//! Native SMS history wire and cursor candidate. No bound provider transport,
//! admitted ingress owner, durable receipt producer or cursor write exists here.
use crate::sms_gateway_timestamp::{decode_timestamp, VerifiedNaiveTimezone};
use serde_json::Value;

#[path = "sms_native_history_inbox.rs"]
mod captured_inbox;
pub(crate) use captured_inbox::sms_address;

const LIMIT: usize = 100;
const PATH: &str = "/v1/history";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistoryCursor {
    after_id: u64,
    snapshot_id: u64,
    initialized: bool,
    pending_ids: Vec<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoryError {
    InvalidCursor,
    InvalidPage,
    UnsupportedTimestamp,
    ChangedCursor,
    MissingDeliveryObservation,
}

fn positive_pending(value: Option<&Value>) -> Option<Vec<u64>> {
    let Some(value) = value else {
        return Some(Vec::new());
    };
    let rows = value.as_array()?;
    if rows.len() > LIMIT {
        return None;
    }
    rows.iter()
        .map(|value| value.as_u64().filter(|id| *id > 0))
        .collect()
}

impl HistoryCursor {
    /// Supported canonical legacy stored cursor. Missing is initial, but
    /// malformed stored data never resets a cursor or drops pending IDs.
    pub fn from_existing_json(raw: Option<&str>) -> Result<Self, HistoryError> {
        let Some(raw) = raw.filter(|raw| !raw.is_empty()) else {
            return Ok(Self {
                after_id: 0,
                snapshot_id: 0,
                initialized: false,
                pending_ids: Vec::new(),
            });
        };
        let row: Value = serde_json::from_str(raw).map_err(|_| HistoryError::InvalidCursor)?;
        let after_id = row
            .get("after_id")
            .and_then(Value::as_u64)
            .ok_or(HistoryError::InvalidCursor)?;
        let snapshot_id = match row.get("snapshot_id") {
            Some(value) => value.as_u64().ok_or(HistoryError::InvalidCursor)?,
            None => 0,
        };
        let initialized = row
            .get("initialized")
            .and_then(Value::as_bool)
            .ok_or(HistoryError::InvalidCursor)?;
        let pending_ids =
            positive_pending(row.get("pending_ids")).ok_or(HistoryError::InvalidCursor)?;
        if snapshot_id != 0 && snapshot_id < after_id {
            return Err(HistoryError::InvalidCursor);
        }
        Ok(Self {
            after_id,
            snapshot_id,
            initialized,
            pending_ids,
        })
    }

    /// Exact fixed GET path and legacy 65-second deadline, no endpoint/token
    /// or network operation. Pending list order survives URL encoding.
    pub fn request(&self) -> HistoryRequest {
        HistoryRequest::build(self.after_id, self.snapshot_id, &self.pending_ids)
    }
}

pub struct HistoryRequest {
    relative_path: String,
    timeout_seconds: u64,
    after_id: u64,
}
impl HistoryRequest {
    /// Existing host position only; no invented initialized state, owner,
    /// cursor commit, or arbitrary route. The provider page size is fixed.
    pub fn from_existing_position(
        after_id: u64,
        snapshot_id: u64,
        pending_ids: &[u64],
    ) -> Result<Self, HistoryError> {
        if (snapshot_id != 0 && snapshot_id < after_id)
            || pending_ids.len() > LIMIT
            || pending_ids.contains(&0)
        {
            return Err(HistoryError::InvalidCursor);
        }
        Ok(Self::build(after_id, snapshot_id, pending_ids))
    }
    fn build(after_id: u64, snapshot_id: u64, pending_ids: &[u64]) -> Self {
        let mut path =
            format!("{PATH}?after_id={after_id}&snapshot_id={snapshot_id}&limit={LIMIT}");
        if !pending_ids.is_empty() {
            path.push_str("&pending_ids=");
            path.push_str(
                &pending_ids
                    .iter()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join("%2C"),
            );
        }
        Self {
            relative_path: path,
            timeout_seconds: 65,
            after_id,
        }
    }
    pub fn relative_path(&self) -> &str {
        &self.relative_path
    }
    pub fn timeout_seconds(&self) -> u64 {
        self.timeout_seconds
    }
    /// Validate only bounded continuation metadata, before the existing host
    /// timezone decoder and durable sink receipt/cursor path.
    pub fn validate_response_position(&self, response: &Value) -> Result<(), HistoryError> {
        page_position(self.after_id, response).map(|_| ())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HistoryDirection {
    Incoming,
    Outgoing,
}

struct HistoryMessageMetadata {
    id: String,
    direction: HistoryDirection,
    received_at: f64,
    captured: captured_inbox::CapturedSmsInbox,
}

/// Canonical ordinary item from an observed page, not an admission
/// or durable receipt. The selected writer must consume every item together.
pub struct SmsHistoryRow<'a> {
    pub message_id:&'a str,
    pub sender:&'a str,
    pub body:&'a str,
    pub received_at:f64,
    pub provider_read:Option<bool>,
    pub reconciliation:bool,
    pub direction:&'static str,
    pub outbox_receipt:&'a str,
}
pub struct SmsHistorySelection<'a> {
    pub rows:Vec<SmsHistoryRow<'a>>,
    pub cursor:String,
}
pub struct HistoryPage {
    previous: HistoryCursor,
    next: HistoryCursor,
    messages: Vec<HistoryMessageMetadata>,
}

fn page_position(
    after_id: u64,
    response: &Value,
) -> Result<(&Vec<Value>, Vec<u64>, u64, u64, bool), HistoryError> {
    let rows = response
        .get("messages")
        .and_then(Value::as_array)
        .ok_or(HistoryError::InvalidPage)?;
    // Pending rechecks may add up to 100 rows beyond the 100-row page.
    if rows.len() > LIMIT * 2 {
        return Err(HistoryError::InvalidPage);
    }
    let pending_ids =
        positive_pending(response.get("pending_ids")).ok_or(HistoryError::InvalidPage)?;
    let next_after_id = response
        .get("next_after_id")
        .and_then(Value::as_u64)
        .ok_or(HistoryError::InvalidPage)?;
    let snapshot_id = response
        .get("snapshot_id")
        .and_then(Value::as_u64)
        .ok_or(HistoryError::InvalidPage)?;
    let has_more = response
        .get("has_more")
        .and_then(Value::as_bool)
        .ok_or(HistoryError::InvalidPage)?;
    if next_after_id < after_id || (has_more && snapshot_id < next_after_id) {
        return Err(HistoryError::InvalidPage);
    }
    Ok((rows, pending_ids, next_after_id, snapshot_id, has_more))
}

/// Untrusted provider page. The existing ISO timestamp codec refuses
/// unsupported or unverified local time; captured ordinary message content stays private.
/// Non-delivered draft/outbox directions are excluded exactly as legacy does.
pub fn observe_page(
    previous: &HistoryCursor,
    response: &Value,
    timezone: Option<&dyn VerifiedNaiveTimezone>,
) -> Result<HistoryPage, HistoryError> {
    let (rows, pending_ids, next_after_id, snapshot_id, has_more) =
        page_position(previous.after_id, response)?;
    let mut messages = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for row in rows {
        if !row.is_object() {
            return Err(HistoryError::InvalidPage);
        }
        let direction = match row.get("direction").and_then(Value::as_str) {
            Some("incoming") => HistoryDirection::Incoming,
            Some("outgoing") => HistoryDirection::Outgoing,
            _ => continue,
        };
        let id = row
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| id.starts_with("sms-native:") && id.len() > "sms-native:".len())
            .ok_or(HistoryError::InvalidPage)?;
        if !seen.insert(id) {
            return Err(HistoryError::InvalidPage);
        }
        let address_present = row
            .get("contact_number")
            .and_then(Value::as_str)
            .is_some_and(|address| {
                address
                    .chars()
                    .any(|c| !c.is_whitespace() && !matches!(c, '\u{1c}'..='\u{1f}'))
            });
        if !address_present || !row.get("body").is_some_and(Value::is_string) {
            return Err(HistoryError::InvalidPage);
        }
        let timestamp = row
            .get("receivedAt")
            .and_then(Value::as_str)
            .ok_or(HistoryError::InvalidPage)?;
        let received_at = decode_timestamp(timestamp, timezone)
            .map_err(|_| HistoryError::UnsupportedTimestamp)?;
        let captured =
            captured_inbox::captured_item(row, id, direction, received_at, !previous.initialized)?;
        messages.push(HistoryMessageMetadata {
            id: id.to_owned(),
            direction,
            received_at,
            captured,
        });
    }
    Ok(HistoryPage {
        previous: previous.clone(),
        next: HistoryCursor {
            after_id: next_after_id,
            snapshot_id: if has_more { snapshot_id } else { 0 },
            initialized: previous.initialized || !has_more,
            pending_ids,
        },
        messages,
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ObservedDeliveryOutcome {
    Confirmed,
    Failed,
    Unknown,
}

struct ObservedDelivery<'a> {
    id: &'a str,
    outcome: ObservedDeliveryOutcome,
}

/// A candidate only, never an authorization, a persisted cursor, an ACK, or
/// a proof of provider/owner identity. Future real sink custody must supply
/// exact confirmed same-account deliveries, not caller booleans.
struct CursorCandidate {
    next: HistoryCursor,
}

impl HistoryPage {
    /// All-or-nothing selected ordinary history. The actual gateway receipt
    /// candidate is retained, never treated as approval or a send outcome.
    pub fn ordinary_selection(&self,prior:Option<&str>)->Result<SmsHistorySelection<'_>,HistoryError>{
        if HistoryCursor::from_existing_json(prior)?!=self.previous{return Err(HistoryError::ChangedCursor);}
        let mut rows=Vec::with_capacity(self.messages.len());
        for item in &self.messages {
            if !item.id.strip_prefix("sms-native:").is_some_and(|id|id.parse::<u64>().is_ok_and(|n|n>0 && n.to_string()==id)) {
                return Err(HistoryError::MissingDeliveryObservation);
            }
            rows.push(item.captured.ordinary(item.direction)?);
        }
        let pending=self.next.pending_ids.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
        // Exact legacy json.dumps field ordering/ordinary formatting; no
        // value is written or considered durable by this proposal.
        let cursor=format!(r#"{{"after_id": {}, "snapshot_id": {}, "initialized": {}, "pending_ids": [{}]}}"#,self.next.after_id,self.next.snapshot_id,self.next.initialized,pending);
        Ok(SmsHistorySelection{rows,cursor})
    }

    /// The earlier incoming-only boundary remains explicit for callers that
    /// cannot yet consume actual outgoing observations.
    pub fn incoming_selection(&self,prior:Option<&str>)->Result<SmsHistorySelection<'_>,HistoryError>{
        let selected=self.ordinary_selection(prior)?;
        if selected.rows.iter().any(|row|row.direction!="incoming"){return Err(HistoryError::MissingDeliveryObservation);}
        Ok(selected)
    }
    pub fn selected_count(&self) -> usize {
        self.messages.len()
    }

    pub fn reconciliation(&self) -> bool {
        !self.previous.initialized
    }

    fn cursor_candidate(
        &self,
        current: &HistoryCursor,
        observations: &[ObservedDelivery<'_>],
    ) -> Result<CursorCandidate, HistoryError> {
        if current != &self.previous {
            return Err(HistoryError::ChangedCursor);
        }
        if observations.len() != self.messages.len()
            || observations
                .iter()
                .zip(&self.messages)
                .any(|(receipt, row)| {
                    receipt.id != row.id || receipt.outcome != ObservedDeliveryOutcome::Confirmed
                })
        {
            return Err(HistoryError::MissingDeliveryObservation);
        }
        Ok(CursorCandidate {
            next: self.next.clone(),
        })
    }
}

#[cfg(test)]
#[path = "sms_native_history_tests.rs"]
mod tests;
