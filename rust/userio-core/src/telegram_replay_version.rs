//! Metadata comparison from the legacy Telegram passive native replay path.
//! The caller MUST already verify this is the exact same owned record,
//! conversation, source/account, and direction context, on one trusted
//! snapshot. No message identity, body, ACK, write, token, admission or
//! provider authority is acquired or returned by this observation.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Direction {
    Incoming,
    Outgoing,
}

/// Raw original native timestamp type, before the envelope's fallback
/// arrival timestamp. Missing, string, bool and other types are unavailable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum OriginalNativeTime {
    Integer(i128),
    Float(f64),
    Unavailable,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SameRecordReplayFacts {
    pub prior_received_at: f64,
    pub prior_direction: Direction,
    pub prior_edited_at: Option<f64>,
    pub incoming_direction: Direction,
    pub original_native_at: OriginalNativeTime,
    pub incoming_edited_at: Option<f64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VersionObservation {
    NewerEditObserved,
    NoObservation,
}

fn original_timestamp(value: OriginalNativeTime) -> Option<f64> {
    let time = match value {
        OriginalNativeTime::Integer(value) => {
            let time = value as f64;
            // Do not round a large integer into equality with the stored
            // REAL timestamp; Python compares ints and floats exactly.
            if time >= -(i128::MIN as f64) || time as i128 != value {
                return None;
            }
            time
        }
        OriginalNativeTime::Float(value) => value,
        OriginalNativeTime::Unavailable => return None,
    };
    (time.is_finite() && time > 0.0).then_some(time)
}

/// Exactly the ordinary legacy _superseded_native_delivery comparison.
/// A positive observation is NOT authority to suppress, acknowledge or
/// ingest. The caller must own the surrounding exact row/replay checks and
/// durable receipt effects; unsupported/nonfinite metadata proves nothing.
pub(crate) fn observe(facts: &SameRecordReplayFacts) -> VersionObservation {
    let Some(original) = original_timestamp(facts.original_native_at) else {
        return VersionObservation::NoObservation;
    };
    let Some(prior_edit) = facts.prior_edited_at.filter(|v| v.is_finite()) else {
        return VersionObservation::NoObservation;
    };
    let incoming_edit = facts.incoming_edited_at.unwrap_or(0.0);
    if !facts.prior_received_at.is_finite()
        || !incoming_edit.is_finite()
        || facts.prior_received_at != original
        || facts.prior_direction != facts.incoming_direction
    {
        return VersionObservation::NoObservation;
    }
    if prior_edit > original.max(incoming_edit) {
        VersionObservation::NewerEditObserved
    } else {
        VersionObservation::NoObservation
    }
}

#[cfg(test)]
#[path = "telegram_replay_version_tests.rs"]
mod tests;
