//! Negative/metadata-only post-receive and watermark observations from
//! legacy inbound_connector._event and store.telegram_mirror_state.
//! All evidence must come from the same existing trusted event/owner/account/
//! source/route and receive or prior-key producer. No such native producer is
//! bound yet. These DTOs and outputs never mint a receipt, ACK, read mark,
//! query, write instruction, provenance or eligibility.
use crate::{
    inbox_envelope_metadata::scalar_text,
    telegram_native_event::{EventShape, UntrustedEvent},
    telegram_replay_readback::Equality,
};
use serde_json::Value;

pub(crate) struct ScopeFacts<'a> {
    pub event: &'a UntrustedEvent<'a>,
    pub owner: Equality,
    pub account: Equality,
    pub source: Equality,
    pub route: Equality,
    pub enabled_read_scope: Equality,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReceiveCompletion {
    Confirmed,
    Refused,
    Unavailable,
}

/// Confirmed is actual exact terminal receive evidence, never simply
/// "no refusal observed" from an earlier negative predicate.
pub(crate) struct ReceiveFacts<'a> {
    pub event: &'a UntrustedEvent<'a>,
    pub completion: ReceiveCompletion,
    pub owner: Equality,
    pub account: Equality,
    pub source: Equality,
    pub message: Equality,
    pub direction: Equality,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PriorPresence {
    Absent,
    Existing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PriorState {
    Origin(PriorPresence),
    Watermark(Option<i64>),
}

pub(crate) struct PriorFacts<'a> {
    pub event: &'a UntrustedEvent<'a>,
    // Exact same scoped event key (origin) or exact same peer (watermark).
    pub key: Equality,
    pub owner: Equality,
    pub account: Equality,
    pub source: Equality,
    pub state: PriorState,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OriginClaim {
    Connector,
    Unattributed,
    GapIncomplete,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConflictObservation {
    NoExistingRecordObserved,
    ConnectorPrecedenceObserved,
    ExistingOriginPreserved,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Observation {
    ScopeRefused,
    ScopeUnavailable,
    ReceiveRefused,
    ReceiveRequired,
    IncomingNoOriginRecord,
    MissingOrigin,
    InvalidOrigin,
    PriorRefused,
    PriorRequired,
    InvalidReadScope,
    InvalidWatermark,
    UnsupportedWatermark,
    // These are only policy observations, never a row mutation or cursor ACK.
    Origin {
        claim: OriginClaim,
        conflict: ConflictObservation,
    },
    OutboxWatermark {
        prior: Option<i64>,
        supplied: Option<i64>,
        maximum: i64,
    },
}

fn compare(values: &[Equality]) -> Equality {
    if values.contains(&Equality::Different) {
        Equality::Different
    } else if values.contains(&Equality::Unavailable) {
        Equality::Unavailable
    } else {
        Equality::Equal
    }
}

fn prior<'a>(
    event: &'a UntrustedEvent<'a>,
    facts: Option<&PriorFacts<'a>>,
) -> Result<PriorState, Observation> {
    let facts = facts.ok_or(Observation::PriorRequired)?;
    if !std::ptr::eq(event, facts.event) {
        return Err(Observation::PriorRefused);
    }
    match compare(&[facts.key, facts.owner, facts.account, facts.source]) {
        Equality::Equal => Ok(facts.state),
        Equality::Different => Err(Observation::PriorRefused),
        Equality::Unavailable => Err(Observation::PriorRequired),
    }
}

/// Legacy conflict predicate only updates the origin for an new
/// connector claim, preserving any existing received_at and all other keys.
fn origin<'a>(
    event: &'a UntrustedEvent<'a>,
    claim: OriginClaim,
    facts: Option<&PriorFacts<'a>>,
) -> Observation {
    let presence = match prior(event, facts) {
        Ok(PriorState::Origin(presence)) => presence,
        Ok(_) => return Observation::PriorRefused,
        Err(observation) => return observation,
    };
    let conflict = match (presence, claim) {
        (PriorPresence::Absent, _) => ConflictObservation::NoExistingRecordObserved,
        (PriorPresence::Existing, OriginClaim::Connector) => {
            ConflictObservation::ConnectorPrecedenceObserved
        }
        (PriorPresence::Existing, _) => ConflictObservation::ExistingOriginPreserved,
    };
    Observation::Origin { claim, conflict }
}

fn watermark(value: &Value) -> Result<Option<i64>, Observation> {
    match value {
        Value::Null => Ok(None),
        Value::Number(n) => {
            if let Some(v) = n.as_i64() {
                if v >= 0 {
                    Ok(Some(v))
                } else {
                    Err(Observation::InvalidWatermark)
                }
            } else if n.as_u64().is_some() {
                Err(Observation::UnsupportedWatermark)
            } else {
                Err(Observation::InvalidWatermark)
            }
        }
        _ => Err(Observation::InvalidWatermark),
    }
}

pub(crate) fn observe<'a>(
    event: &'a UntrustedEvent<'a>,
    scope: &ScopeFacts<'a>,
    receive: Option<&ReceiveFacts<'a>>,
    prior_facts: Option<&PriorFacts<'a>>,
) -> Observation {
    if !std::ptr::eq(event, scope.event) {
        return Observation::ScopeRefused;
    }
    match compare(&[
        scope.owner,
        scope.account,
        scope.source,
        scope.route,
        scope.enabled_read_scope,
    ]) {
        Equality::Different => return Observation::ScopeRefused,
        Equality::Unavailable => return Observation::ScopeUnavailable,
        Equality::Equal => {}
    }
    match &event.kind {
        EventShape::NewMessage {
            outgoing,
            outgoing_origin_claim,
            ..
        } => {
            let Some(receive) = receive else {
                return Observation::ReceiveRequired;
            };
            if !std::ptr::eq(event, receive.event) {
                return Observation::ReceiveRefused;
            }
            match compare(&[
                receive.owner,
                receive.account,
                receive.source,
                receive.message,
                receive.direction,
            ]) {
                Equality::Different => return Observation::ReceiveRefused,
                Equality::Unavailable => return Observation::ReceiveRequired,
                Equality::Equal => {}
            }
            match receive.completion {
                ReceiveCompletion::Refused => return Observation::ReceiveRefused,
                ReceiveCompletion::Unavailable => return Observation::ReceiveRequired,
                ReceiveCompletion::Confirmed => {}
            }
            if !*outgoing {
                return Observation::IncomingNoOriginRecord;
            }
            let Some(claim) = outgoing_origin_claim else {
                return Observation::MissingOrigin;
            };
            let claim = match claim.as_str() {
                Some("connector") => OriginClaim::Connector,
                Some("unattributed") => OriginClaim::Unattributed,
                _ => return Observation::InvalidOrigin,
            };
            origin(event, claim, prior_facts)
        }
        EventShape::GapDetected => origin(event, OriginClaim::GapIncomplete, prior_facts),
        EventShape::OutboxRead { peer_id, max_id } => {
            let Ok(peer) = scalar_text(peer_id) else {
                return Observation::InvalidReadScope;
            };
            let peer_digits = peer.trim_start_matches('-');
            // Exact ordinary ASCII subset of Python lstrip('-').isdigit();
            // unsupported Unicode numeric forms never widen read scope.
            if !event.claimed_account.starts_with("telegram:")
                || peer_digits.is_empty()
                || !peer_digits.bytes().all(|b| b.is_ascii_digit())
            {
                return Observation::InvalidReadScope;
            }
            let supplied = match watermark(max_id) {
                Ok(value) => value,
                Err(observation) => return observation,
            };
            let prior = match prior(event, prior_facts) {
                Ok(PriorState::Watermark(value)) => value,
                Ok(_) => return Observation::PriorRefused,
                Err(observation) => return observation,
            };
            let maximum = prior.unwrap_or(0).max(supplied.unwrap_or(0));
            Observation::OutboxWatermark {
                prior,
                supplied,
                maximum,
            }
        }
    }
}

#[cfg(test)]
#[path = "telegram_event_observations_tests.rs"]
mod tests;
