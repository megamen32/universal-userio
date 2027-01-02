//! Pre-receive observation order from legacy Telegram passive ingestion.
//! Only the verified same-owner/source/account lookup producer under the
//! ingestion lock may supply these metadata facts. Never accept them from
//! request fields. No body, sender data, ACK, admission or effects here.

use crate::telegram_replay_version::{
    observe as observe_version, Direction, OriginalNativeTime, SameRecordReplayFacts,
    VersionObservation,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExpectedConversation {
    Absent,
    Known,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConversationRelation {
    Same,
    Different,
    Unavailable,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PriorFacts {
    pub relation: ConversationRelation,
    pub direction: Direction,
    pub received_at: f64,
    pub edited_at: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Lookup {
    NotQueried,
    Missing,
    Unavailable,
    Found(PriorFacts),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PriorOrigin {
    Canonical,
    LegacySuffix,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReplayObservation {
    NoReplayObservation,
    StoredSenderRetentionObserved,
    StoredSenderAndNewerEditObserved,
    DirectionRefusal,
    LegacySuffixLookupRequired,
    ProofUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Observation {
    // Canonical prior is retained even when not in the expected conversation:
    // later terminal reconciliation independently verifies its conversation.
    pub selected: Option<PriorOrigin>,
    pub replay: ReplayObservation,
}

pub(crate) fn observe(
    expected: ExpectedConversation,
    canonical: Lookup,
    legacy_suffix: Lookup,
    incoming_direction: Direction,
    original_native_at: OriginalNativeTime,
    incoming_edited_at: Option<f64>,
) -> Observation {
    use ReplayObservation::*;
    let result = |selected, replay| Observation { selected, replay };
    if expected == ExpectedConversation::Unavailable {
        return result(None, ProofUnavailable);
    }
    let (origin, prior) = match canonical {
        Lookup::Found(prior) => (PriorOrigin::Canonical, prior),
        Lookup::Missing if expected == ExpectedConversation::Known => match legacy_suffix {
            Lookup::Found(prior) if prior.relation == ConversationRelation::Same => {
                (PriorOrigin::LegacySuffix, prior)
            }
            Lookup::Found(prior) if prior.relation == ConversationRelation::Different => {
                return result(None, NoReplayObservation);
            }
            Lookup::Missing => return result(None, NoReplayObservation),
            Lookup::NotQueried => return result(None, LegacySuffixLookupRequired),
            _ => return result(None, ProofUnavailable),
        },
        Lookup::Missing => return result(None, NoReplayObservation),
        _ => return result(None, ProofUnavailable),
    };
    let selected = Some(origin);
    if expected == ExpectedConversation::Absent || prior.relation == ConversationRelation::Different
    {
        return result(selected, NoReplayObservation);
    }
    if prior.relation == ConversationRelation::Unavailable {
        return result(selected, ProofUnavailable);
    }
    if prior.direction != incoming_direction {
        return result(selected, DirectionRefusal);
    }
    // The legacy sender-retention choice precedes the newer-edit comparison.
    // These are only observations, never a choice to suppress receive or ACK.
    let version = observe_version(&SameRecordReplayFacts {
        prior_received_at: prior.received_at,
        prior_direction: prior.direction,
        prior_edited_at: prior.edited_at,
        incoming_direction,
        original_native_at,
        incoming_edited_at,
    });
    let replay = match version {
        VersionObservation::NewerEditObserved => StoredSenderAndNewerEditObserved,
        VersionObservation::NoObservation => StoredSenderRetentionObserved,
    };
    result(selected, replay)
}

#[cfg(test)]
#[path = "telegram_replay_prior_tests.rs"]
mod tests;
