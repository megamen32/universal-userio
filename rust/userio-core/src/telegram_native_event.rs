//! Structural predecessor of legacy inbound_connector._event.
//! All fields are untrusted claims. No event approval, receipt, read mark,
//! query, provider access, account match or route authorization is produced.
//! Date conversion and outgoing origin validation remain later stages.

use serde_json::Value;

#[derive(Debug, PartialEq)]
pub(crate) struct UntrustedEvent<'a> {
    pub claimed_account: &'a str,
    pub claimed_route: &'a str,
    pub cursor: &'a str,
    pub kind: EventShape<'a>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum EventShape<'a> {
    OutboxRead {
        peer_id: &'a Value,
        max_id: &'a Value,
    },
    NewMessage {
        outgoing: bool,
        peer_id: &'a Value,
        id: &'a Value,
        body: &'a Value,
        // Existing exact ISO timestamp conversion is still required, before
        // constructing or receiving any canonical inbox message.
        raw_date: &'a str,
        sender_id: Option<&'a Value>,
        reply_to_msg_id: Option<&'a Value>,
        // Incoming ignores origin. For outgoing the legacy checks it only
        // AFTER actual receive; these are raw fields, never provenance.
        outgoing_origin_claim: Option<&'a Value>,
    },
    GapDetected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EventError {
    NotEventFrame,
    ScopeShapeDenied,
    MalformedEvent,
    UnsupportedEvent,
}

/// Preserve exact outer event frame and pre-store cursor/account/route shape,
/// then fixed per-kind literal booleans and required fields. No claimed value
/// is evidence of the registered owner, enabled account or allowed route.
pub(crate) fn decode(payload: &Value) -> Result<UntrustedEvent<'_>, EventError> {
    let outer = payload.as_object().ok_or(EventError::NotEventFrame)?;
    if outer.len() != 3
        || !outer.contains_key("route_id")
        || !outer.contains_key("account_id")
        || !outer.contains_key("event")
    {
        return Err(EventError::NotEventFrame);
    }
    let account = outer["account_id"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or(EventError::ScopeShapeDenied)?;
    let route = outer["route_id"]
        .as_str()
        .filter(|v| *v == "telegram")
        .ok_or(EventError::ScopeShapeDenied)?;
    let event = outer["event"]
        .as_object()
        .ok_or(EventError::ScopeShapeDenied)?;
    let cursor = event
        .get("cursor")
        .and_then(Value::as_str)
        .filter(|s| (1..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit()))
        .ok_or(EventError::ScopeShapeDenied)?;
    let required = |key| event.get(key).ok_or(EventError::MalformedEvent);
    let kind = match required("event_type")?.as_str() {
        Some("message_read") if event.get("inbox").and_then(Value::as_bool) == Some(false) => {
            EventShape::OutboxRead {
                peer_id: required("peer_id")?,
                max_id: required("max_id")?,
            }
        }
        Some("new_message") => {
            let message = required("message")?
                .as_object()
                .ok_or(EventError::MalformedEvent)?;
            let required = |key| message.get(key).ok_or(EventError::MalformedEvent);
            let outgoing = required("outgoing")?
                .as_bool()
                .ok_or(EventError::MalformedEvent)?;
            EventShape::NewMessage {
                outgoing,
                peer_id: required("peer_id")?,
                id: required("id")?,
                body: required("message")?,
                raw_date: required("date")?
                    .as_str()
                    .ok_or(EventError::MalformedEvent)?,
                sender_id: message.get("sender_id"),
                reply_to_msg_id: message.get("reply_to_msg_id"),
                outgoing_origin_claim: if outgoing { event.get("origin") } else { None },
            }
        }
        Some("gap_detected") => EventShape::GapDetected,
        _ => return Err(EventError::UnsupportedEvent),
    };
    Ok(UntrustedEvent {
        claimed_account: account,
        claimed_route: route,
        cursor,
        kind,
    })
}

#[cfg(test)]
#[path = "telegram_native_event_tests.rs"]
mod tests;
