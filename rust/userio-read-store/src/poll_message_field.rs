//! Test-only adjacent stored aggregate field for existing message-read
//! response. No new tool/route, owner/permission construction, refresh,
//! acknowledgement or modification. No claim that Python has a poll table.
use super::{read_poll_record, CanonicalProviderBinding, PollObservationEffect, PollStoreError};
use crate::AdmittedOwner;
use rusqlite::Connection;
use serde_json::{json, Value};

pub(super) struct VerifiedMessageRead<'a> {
    pub(super) owner: &'a AdmittedOwner<'a>,
    pub(super) tool: &'a str,
    pub(super) channel: &'a str,
    pub(super) message_id: &'a str,
    pub(super) conversation_id: &'a str,
    pub(super) account_ref: &'a str,
    // These are already resolved by the existing admitted route, not JSON.
    pub(super) read_allowed: bool,
    pub(super) ignored: bool,
    pub(super) message_at: f64,
    pub(super) binding: &'a CanonicalProviderBinding<'a>,
}

#[derive(Debug, PartialEq)]
pub(super) enum PollField {
    // Lack of an observation is not evidence that the message has no poll.
    NoCurrentObservation,
    Field(Value),
}

#[derive(Debug)]
pub(super) enum FieldError {
    Refused,
    Storage(PollStoreError),
}

/// Only supplies the nested message field, not a fully enriched message.
/// The caller still needs the existing same-snapshot message response.
/// The exact admitted tool/scope and timestamp gate run before projection.
pub(super) fn read_field(
    effect: &PollObservationEffect<'_>,
    fact: &VerifiedMessageRead<'_>,
) -> Result<PollField, FieldError> {
    read_field_from_snapshot(effect.connection, fact)
}

pub(super) fn check_fact(fact: &VerifiedMessageRead<'_>) -> Result<(), FieldError> {
    let scope = fact.binding.scope;
    if fact.tool != "userio.channels.read"
        || !fact.read_allowed
        || fact.ignored
        || fact.channel != "telegram"
        || scope.user_id != fact.owner.user_id()
        || scope.channel != fact.channel
        || scope.message_id != fact.message_id
        || scope.conversation_id != fact.conversation_id
        || scope.account_ref != fact.account_ref
        || !fact.message_at.is_finite()
    {
        return Err(FieldError::Refused);
    }
    Ok(())
}

pub(super) fn read_field_from_snapshot(
    connection: &Connection,
    fact: &VerifiedMessageRead<'_>,
) -> Result<PollField, FieldError> {
    check_fact(fact)?;
    let Some(record) = read_poll_record(connection, fact.owner, Some(fact.binding))
        .map_err(FieldError::Storage)?
    else {
        return Ok(PollField::NoCurrentObservation);
    };
    if record.get("message_at").and_then(Value::as_f64) != Some(fact.message_at) {
        return Err(FieldError::Refused);
    }
    // Existing effect reconstructs the validated aggregate. Internal owner,
    // provider/peer IDs, observation timestamp and provenance do not become
    // new fields in the public message.
    let aggregate = record.get("poll").ok_or(FieldError::Refused)?;
    Ok(PollField::Field(json!({"poll":aggregate})))
}
