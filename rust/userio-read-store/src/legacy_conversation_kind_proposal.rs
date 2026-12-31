//! Exact legacy unknown-conversation classification predicates, as a
//! blocked proposal only. The retained configured bootstrap observation
//! is read-only. This is not a policy/eligibility decision and cannot change
//! account, peer, key, grants, dispatch or any persisted value.

use crate::configured_owner_principal::earliest_owner_bootstrap_observation::ExistingBootstrapObservation;

pub(crate) struct ConversationKindFacts<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) peer_id: &'a str,
    pub(crate) sender: &'a str,
    pub(crate) conversation_kind: &'a str,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum ProposedLegacyKind {
    Direct,
    Group,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum KindProposalBlocker {
    MissingVerifiedWriterOwner,
    MissingCompleteWriterSnapshot,
    MissingPolicyEligibilityProof,
}

#[derive(Eq, PartialEq)]
pub(crate) struct UncommittableKindProposal<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) expected_kind: &'static str,
    pub(crate) proposed_kind: ProposedLegacyKind,
    pub(crate) blocked: [KindProposalBlocker; 3],
}

#[derive(Eq, PartialEq)]
pub(crate) enum KindProposalDecision<'a> {
    NoChange,
    OwnerMismatch,
    MalformedMetadata,
    Proposed(UncommittableKindProposal<'a>),
}

// The legacy constructor uses SQLite's built-in LIKE with default ASCII
// case-folding. Match only its fixed prefix/suffix literals, not Unicode
// lowercasing or fuzzy provider matching.
fn legacy_like_prefix(input: &str, prefix: &str) -> bool {
    input
        .get(..prefix.len())
        .is_some_and(|value| value.eq_ignore_ascii_case(prefix))
}
fn legacy_like_suffix(input: &str, suffix: &str) -> bool {
    input
        .len()
        .checked_sub(suffix.len())
        .and_then(|start| input.get(start..))
        .is_some_and(|value| value.eq_ignore_ascii_case(suffix))
}

/// Preserve the four ordered legacy classification predicates after the
/// earlier peer recovery. The result is a proposed literal kind, never a
/// validation that the conversation may be used for any operation.
pub(crate) fn propose_legacy_conversation_kind<'a>(
    owner: &ExistingBootstrapObservation<'_>,
    facts: &ConversationKindFacts<'a>,
) -> KindProposalDecision<'a> {
    use KindProposalDecision::*;
    use ProposedLegacyKind::*;
    if owner.configured_facts().user_id() != facts.owner_id {
        return OwnerMismatch;
    }
    if facts.owner_id.is_empty() || facts.conversation_id.is_empty() {
        return MalformedMetadata;
    }
    if facts.conversation_kind != "unknown" {
        return NoChange;
    }
    if [facts.source, facts.peer_id, facts.sender]
        .iter()
        .any(|value| value.contains('\0'))
    {
        return MalformedMetadata;
    }
    // SQLite GLOB '[0-9]*' means one ASCII digit followed by any suffix,
    // not an all-digit identity proof. Preserve the legacy result only as
    // metadata; do not make a positive authorization inference from it.
    let proposed = if facts.source == "telegram"
        && facts
            .peer_id
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_digit())
    {
        Direct
    } else if matches!(
        facts.source,
        "mail" | "email" | "gmail" | "sms" | "phone" | "chatgpt" | "max"
    ) || legacy_like_prefix(facts.source, "gmail:")
        || legacy_like_prefix(facts.source, "chatgpt:")
    {
        Direct
    } else if facts.source == "whatsapp" && legacy_like_suffix(facts.sender, "@g.us") {
        Group
    } else if facts.source == "whatsapp"
        && (legacy_like_suffix(facts.sender, "@s.whatsapp.net")
            || legacy_like_suffix(facts.sender, "@lid"))
    {
        Direct
    } else {
        return NoChange;
    };
    Proposed(UncommittableKindProposal {
        owner_id: facts.owner_id,
        conversation_id: facts.conversation_id,
        expected_kind: "unknown",
        proposed_kind: proposed,
        blocked: [
            KindProposalBlocker::MissingVerifiedWriterOwner,
            KindProposalBlocker::MissingCompleteWriterSnapshot,
            KindProposalBlocker::MissingPolicyEligibilityProof,
        ],
    })
}

#[cfg(test)]
#[path = "legacy_conversation_kind_proposal_tests.rs"]
mod tests;
