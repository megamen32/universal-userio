//! Structural predecessor of legacy inbound_connector.ingest/_ingest_locked.
//! Only the direct incoming message frame is decoded here. These are claimed
//! identifiers, not a match to a registered owner/account or allowed route.
//! No event processing, provider, credential, ACK or write operation.

use crate::{
    inbox_envelope::{self, DecodedInbox, EnvelopeError},
    inbox_envelope_metadata::Direction,
};
use serde_json::Value;

#[derive(Debug, PartialEq)]
pub(crate) struct UntrustedMessageFrame<'a> {
    pub claimed_account: &'a str,
    // Preserve the raw route claim for the independent, later verified gate.
    pub claimed_route: &'a Value,
    message: DecodedInbox<'a>,
    // Exact legacy lexical suffix, not a verified stored record reference.
    legacy_suffix_start: usize,
}

impl UntrustedMessageFrame<'_> {
    pub(crate) fn message(&self) -> &DecodedInbox<'_> {
        &self.message
    }

    pub(crate) fn legacy_suffix(&self) -> &str {
        &self.message.metadata.message_id[self.legacy_suffix_start..]
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Frame<'a> {
    Direct(UntrustedMessageFrame<'a>),
    EventRequiresSeparateHandler,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FrameError {
    ScopeShapeDenied,
    Envelope(EnvelopeError),
}

fn ascii_peer(value: &str) -> bool {
    let digits = value.strip_prefix('-').unwrap_or(value);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn positive_ascii_id(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(|b| (b'1'..=b'9').contains(b))
        && value.bytes().all(|b| b.is_ascii_digit())
}

/// Shared exact claimed-account lexical self-consistency used by direct
/// incoming and native event paths. Never a registered account match.
pub(crate) fn lexical_suffix_start(
    m: &crate::inbox_envelope_metadata::Metadata,
    account: &str,
    expected_direction: Direction,
) -> Option<usize> {
    if m.source != "telegram" || m.direction != expected_direction || !ascii_peer(&m.peer_id) {
        return None;
    }
    let prefix = format!("{account}|{}:", m.peer_id);
    if !m
        .message_id
        .strip_prefix(prefix.as_str())
        .is_some_and(positive_ascii_id)
    {
        return None;
    }
    // Exact UTF-8 lexical prefix, equivalent to Python's account character slice.
    Some(account.len() + 1)
}

/// Mirrors exact direct-message frame and lexical source restrictions,
/// checking self-consistency against the *claimed* account only. The caller
/// still needs the actual registered account match, read capability, owner,
/// allowed route, room identity, replay/readback and effect transaction.
pub(crate) fn decode(payload: &Value, arrival: f64) -> Result<Frame<'_>, FrameError> {
    let object = payload.as_object().ok_or(FrameError::ScopeShapeDenied)?;
    if object.len() == 3
        && object.contains_key("route_id")
        && object.contains_key("account_id")
        && object.contains_key("event")
    {
        return Ok(Frame::EventRequiresSeparateHandler);
    }
    if object.len() != 3
        || !object.contains_key("route_id")
        || !object.contains_key("account_id")
        || !object.contains_key("message")
    {
        return Err(FrameError::ScopeShapeDenied);
    }
    // Legacy envelope validation occurs before the connector identity checks.
    let message =
        inbox_envelope::decode(&object["message"], arrival).map_err(FrameError::Envelope)?;
    let account = object["account_id"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or(FrameError::ScopeShapeDenied)?;
    let legacy_suffix_start = lexical_suffix_start(&message.metadata, account, Direction::Incoming)
        .ok_or(FrameError::ScopeShapeDenied)?;
    Ok(Frame::Direct(UntrustedMessageFrame {
        claimed_account: account,
        claimed_route: &object["route_id"],
        message,
        legacy_suffix_start,
    }))
}

#[cfg(test)]
#[path = "telegram_direct_frame_tests.rs"]
mod tests;
