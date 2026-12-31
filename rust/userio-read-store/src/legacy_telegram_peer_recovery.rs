//! Exact first peer-id recovery predicate of legacy workspace policy migration.
//! Only a retained read-only configured bootstrap observation and already
//! projected nonsecret metadata may produce a blocked proposal. No effects,
//! classification, conversation-key changes, or policy eligibility decisions.

use crate::configured_owner_principal::earliest_owner_bootstrap_observation::ExistingBootstrapObservation;

pub(crate) struct TelegramConversationFacts<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) peer_id: &'a str,
}
pub(crate) struct TelegramMessageFacts<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) received_at: f64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum PeerRecoveryBlocker {
    MissingVerifiedWriterOwner,
    MissingCompleteWriterSnapshot,
}

/// Descriptive owner-bound candidate, not an accepted account/peer binding
/// or a reusable migration receipt. No new access can follow from it.
#[derive(Eq, PartialEq)]
pub(crate) struct UncommittablePeerProposal<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) expected_peer_id: &'static str,
    pub(crate) proposed_peer_id: &'a str,
    pub(crate) blocked: [PeerRecoveryBlocker; 2],
}

#[derive(Eq, PartialEq)]
pub(crate) enum PeerRecoveryDecision<'a> {
    NoChange,
    OwnerMismatch,
    MalformedMetadata,
    AmbiguousEarliest,
    Proposed(UncommittablePeerProposal<'a>),
}

/// The legacy EXISTS checks for any same-chat Telegram message with a
/// colon, but its ordered scalar subquery reads the earliest Telegram
/// message regardless of whether that row has a colon. Never filter the
/// ordering to colon-bearing rows or choose one of tied earliest times.
pub(crate) fn propose_legacy_telegram_peer<'a>(
    owner: &ExistingBootstrapObservation<'_>,
    conversation: &TelegramConversationFacts<'a>,
    messages: &[TelegramMessageFacts<'a>],
) -> PeerRecoveryDecision<'a> {
    use PeerRecoveryDecision::*;
    if owner.configured_facts().user_id() != conversation.owner_id {
        return OwnerMismatch;
    }
    if conversation.owner_id.is_empty() || conversation.conversation_id.is_empty() {
        return MalformedMetadata;
    }
    if conversation.source != "telegram" || !conversation.peer_id.is_empty() {
        return NoChange;
    }
    let mut any_colon = false;
    let mut earliest: Option<&TelegramMessageFacts<'a>> = None;
    let mut tied = false;
    for message in messages.iter().filter(|message| {
        message.owner_id == conversation.owner_id
            && message.conversation_id == conversation.conversation_id
            && message.source == "telegram"
    }) {
        // SQLite timestamp ordering and string functions must not be
        // approximated for malformed/non-finite projections or embedded NUL.
        if !message.received_at.is_finite() || message.message_id.contains('\0') {
            return MalformedMetadata;
        }
        any_colon |= message.message_id.contains(':');
        match earliest {
            None => earliest = Some(message),
            Some(previous) if message.received_at < previous.received_at => {
                earliest = Some(message);
                tied = false;
            }
            Some(previous) if message.received_at == previous.received_at => {
                tied = true;
            }
            Some(_) => {}
        }
    }
    if !any_colon {
        return NoChange;
    }
    if tied {
        return AmbiguousEarliest;
    }
    let Some(earliest) = earliest else {
        return NoChange;
    };
    // SQLite substr(...,1,instr(...,':')-1) is empty for no colon
    // or a leading colon. The already-empty field remains unchanged.
    let Some((peer, _)) = earliest.message_id.split_once(':') else {
        return NoChange;
    };
    if peer.is_empty() {
        return NoChange;
    }
    Proposed(UncommittablePeerProposal {
        owner_id: conversation.owner_id,
        conversation_id: conversation.conversation_id,
        expected_peer_id: "",
        proposed_peer_id: peer,
        blocked: [
            PeerRecoveryBlocker::MissingVerifiedWriterOwner,
            PeerRecoveryBlocker::MissingCompleteWriterSnapshot,
        ],
    })
}

#[cfg(test)]
#[path = "legacy_telegram_peer_recovery_tests.rs"]
mod tests;
