//! Pure retained-row plan for legacy single local mark_seen.
//! The separate store effect executes it only with an admitted operation and
//! selected writable connection, never as provider ACK or transport admission.
use crate::AdmittedOwner;

const MARK_SEEN: &str = "UPDATE messages SET seen_at=?
    WHERE user_id=? AND source=? AND message_id=? AND seen_at IS NULL";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MarkSeenSelection<'a> {
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    // Optional already retained conversation identity. The legacy single-key
    // UPDATE itself intentionally has no conversation predicate.
    pub(crate) expected_conversation: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ObservedSeenRow<'a> {
    Absent,
    Present {
        conversation_id: &'a str,
        seen: bool,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MarkSeenObservation<'a> {
    pub(crate) owner: &'a str,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) row: ObservedSeenRow<'a>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum MarkSeenCandidate {
    KnownAbsent,
    AlreadySeen,
    SetSeenCandidate { observed_now: f64 },
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum MarkSeenFactsError {
    MissingObservation,
    IncoherentObservation,
}

/// The native admitted mutation caller and actual writer are not established.
/// This candidate only reflects a verified exact owner/source/message row
/// observation. An observed unread row is not a successful affected-row count.
/// Do not add direction, deleted_at, provider_read or conversation filtering
/// to the exact legacy statement; a supplied retained chat mismatch refuses
/// the candidate before any hypothetical execution instead.
pub(crate) fn propose_mark_seen(
    owner: &AdmittedOwner<'_>,
    selection: MarkSeenSelection<'_>,
    observed: Option<MarkSeenObservation<'_>>,
    observed_now: f64,
) -> Result<MarkSeenCandidate, MarkSeenFactsError> {
    use MarkSeenFactsError::*;
    let observed = observed.ok_or(MissingObservation)?;
    if selection.source.is_empty()
        || selection.message_id.is_empty()
        || selection.expected_conversation.is_some_and(str::is_empty)
        || observed.owner != owner.user_id()
        || observed.source != selection.source
        || observed.message_id != selection.message_id
        || !observed_now.is_finite()
    {
        return Err(IncoherentObservation);
    }
    match observed.row {
        ObservedSeenRow::Absent => Ok(MarkSeenCandidate::KnownAbsent),
        ObservedSeenRow::Present {
            conversation_id,
            seen,
        } => {
            if conversation_id.is_empty()
                || selection
                    .expected_conversation
                    .is_some_and(|id| id != conversation_id)
            {
                return Err(IncoherentObservation);
            }
            Ok(if seen {
                MarkSeenCandidate::AlreadySeen
            } else {
                MarkSeenCandidate::SetSeenCandidate { observed_now }
            })
        }
    }
}

#[path = "local_mark_seen_store.rs"]
pub(crate) mod store;

#[cfg(test)]
#[path = "local_mark_seen_candidate_tests.rs"]
mod tests;
