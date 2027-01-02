//! Metadata-only new_message projection from the existing untrusted event
//! shape and exact ordinary ISO date codec. No body access, actual provider,
//! registered owner/account match, origin/provenance, receive or receipt.
use crate::{
    inbox_envelope_metadata::{
        self, raw_scalar_text, scalar_text, DecodeError, Direction, Metadata,
    },
    telegram_direct_frame::lexical_suffix_start,
    telegram_event_date::{self, DateError},
    telegram_native_event::{EventShape, UntrustedEvent},
};
use serde_json::json;

#[derive(Debug, PartialEq)]
pub(crate) struct EventMessageMetadata {
    pub metadata: Metadata,
    pub provider_reply_to: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProjectionError {
    NotNewMessage,
    Scalar(DecodeError),
    Date(DateError),
    EnvelopeMetadata(DecodeError),
    ScopeShapeDenied,
}

/// Mirrors the ordinary event envelope metadata construction and the existing
/// lexical checks against the claimed account. Origin and body remain untouched.
/// Parsed metadata still requires independent registered owner/account/route.
pub(crate) fn project(event: &UntrustedEvent<'_>) -> Result<EventMessageMetadata, ProjectionError> {
    let EventShape::NewMessage {
        outgoing,
        peer_id,
        id,
        raw_date,
        sender_id,
        reply_to_msg_id,
        ..
    } = &event.kind
    else {
        return Err(ProjectionError::NotNewMessage);
    };
    let peer = scalar_text(peer_id).map_err(ProjectionError::Scalar)?;
    let sender = if *outgoing {
        peer.clone()
    } else {
        raw_scalar_text(*sender_id, &peer).map_err(ProjectionError::Scalar)?
    };
    let id = scalar_text(id).map_err(ProjectionError::Scalar)?;
    let expected_direction = if *outgoing {
        Direction::Outgoing
    } else {
        Direction::Incoming
    };
    let received_at = telegram_event_date::timestamp(raw_date).map_err(ProjectionError::Date)?;
    let payload = json!({
        "schema":"universal.inbox.message.v1","source":"telegram","sender":sender,"peer_id":peer,
        "message_id":format!("{}|{}:{}",event.claimed_account,peer,id),
        "direction":if *outgoing {"outgoing"} else {"incoming"},
        "received_at":received_at,"reconciliation":outgoing,
    });
    let metadata = inbox_envelope_metadata::decode(&payload, received_at)
        .map_err(ProjectionError::EnvelopeMetadata)?;
    let provider_reply_to = raw_scalar_text(*reply_to_msg_id, "")
        .map_err(ProjectionError::Scalar)?
        .chars()
        .take(128)
        .collect();
    if lexical_suffix_start(&metadata, event.claimed_account, expected_direction).is_none() {
        return Err(ProjectionError::ScopeShapeDenied);
    }
    Ok(EventMessageMetadata {
        metadata,
        provider_reply_to,
    })
}

#[cfg(test)]
#[path = "telegram_event_message_metadata_tests.rs"]
mod tests;
