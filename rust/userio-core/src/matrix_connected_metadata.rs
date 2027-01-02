//! Exact connected Matrix worker envelope metadata using the native reader's
//! existing projected Message. No body access, account lookup, cursor bytes,
//! provider, owner admission, route invocation, store write or activation.
use crate::matrix_adapter_core::{Direction, Message};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CursorPresence {
    Missing,
    Present, // includes a stored empty cursor; not equivalent to Missing
}

#[derive(Debug, PartialEq)]
pub(crate) struct ConnectedMetadata<'a> {
    pub source: &'a str,
    pub account_ref: &'a str,
    pub local_message_id: String,
    pub sender: &'a str,
    pub received_at: f64,
    pub peer_id: &'a str,
    pub direction: Direction,
    pub conversation_kind: &'static str,
    pub route_hint: &'static str,
    pub reconciliation: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MetadataError {
    InvalidTimestamp,
    MissingFallback,
}

/// Preserve legacy UserAccountPoller.poll_matrix after the already
/// projected reader message. The caller provides its existing verified
/// account/source label and only cursor presence, not a cursor value.
/// route_hint is a legacy metadata label, never a dispatch/admission ticket.
pub(crate) fn project_connected<'a>(
    trusted_source: &'a str,
    message: &Message<'a>,
    cursor_presence: CursorPresence,
    fallback_wall_time: Option<f64>,
) -> Result<ConnectedMetadata<'a>, MetadataError> {
    // Legacy uses message.received_at or time.time(), not None or a
    // positivity test. Do not request/use fallback for a nonzero timestamp.
    let received_at = if message.received_at == 0.0 {
        fallback_wall_time.ok_or(MetadataError::MissingFallback)?
    } else {
        message.received_at
    };
    if !received_at.is_finite() {
        return Err(MetadataError::InvalidTimestamp);
    }
    Ok(ConnectedMetadata {
        source: trusted_source,
        account_ref: trusted_source,
        local_message_id: format!("{}:{}", message.room_id, message.event_id),
        sender: message.sender,
        received_at,
        peer_id: message.room_id,
        direction: message.direction,
        conversation_kind: "unknown",
        route_hint: "matrix-read-only",
        reconciliation: cursor_presence == CursorPresence::Missing,
    })
}

#[cfg(test)]
#[path = "matrix_connected_metadata_tests.rs"]
mod tests;
