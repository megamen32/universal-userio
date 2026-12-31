//! Negative-only legacy Telegram passive ingestion readback reconciliation.
//! These facts MUST come from a verified same-owner/source/account lookup
//! under the surrounding trusted ingestion lock, never request metadata.
//! This module does not read rows, compare real bodies, acquire authority,
//! or produce a durable receipt, acceptance bit, ACK or write instruction.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Equality {
    Equal,
    Different,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReadbackFacts {
    pub conversation: Equality,
    pub direction: Equality,
    pub sender: Equality,
    pub body: Equality,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Lookup {
    NotQueried,
    Missing,
    Unavailable,
    Found(ReadbackFacts),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PriorRelation {
    Absent,
    SameReturnedConversation,
    OtherConversation,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadbackObservation {
    Refused,
    // Canonical lookup was conclusively missing and the verified prior row
    // belongs to the returned conversation. No receipt has been checked yet.
    PriorReadbackRequired,
    // No inequality was observed. This is not admission or an ACK.
    NoRefusalObserved,
}

/// Exact canonical-first lookup/fallback and terminal negative predicate in
/// inbound_connector._ingest_locked after passive receive. An absent expected
/// conversation is distinct from an unavailable comparison. Any failed or
/// incomplete proof is refused except the explicitly required prior lookup.
pub(crate) fn observe(
    canonical: Lookup,
    prior: PriorRelation,
    prior_readback: Lookup,
    expected_conversation: Option<Equality>,
) -> ReadbackObservation {
    let candidate = match canonical {
        Lookup::Found(facts) => facts,
        Lookup::Missing if prior == PriorRelation::SameReturnedConversation => match prior_readback
        {
            Lookup::Found(facts) => facts,
            Lookup::NotQueried => return ReadbackObservation::PriorReadbackRequired,
            _ => return ReadbackObservation::Refused,
        },
        _ => return ReadbackObservation::Refused,
    };
    if expected_conversation.is_some_and(|v| v != Equality::Equal)
        || [
            candidate.conversation,
            candidate.direction,
            candidate.sender,
            candidate.body,
        ]
        .iter()
        .any(|v| *v != Equality::Equal)
    {
        ReadbackObservation::Refused
    } else {
        ReadbackObservation::NoRefusalObserved
    }
}

#[cfg(test)]
#[path = "telegram_replay_readback_tests.rs"]
mod tests;
