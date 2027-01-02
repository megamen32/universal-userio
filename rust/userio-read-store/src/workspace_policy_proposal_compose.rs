//! Compose the existing legacy workspace metadata proposals in their exact
//! relative order on a single projected same-owner snapshot. No writer,
//! eligibility, exclusion, rekey, marker, admission or dispatch is activated.
//! A retained read-only configured owner does not certify snapshot completeness.

use crate::{
    configured_owner_principal::earliest_owner_bootstrap_observation::ExistingBootstrapObservation,
    historical_key_retained_projection::propose_retained_historical_keys,
    legacy_conversation_kind_proposal::{
        propose_legacy_conversation_kind, ConversationKindFacts, KindProposalDecision,
        ProposedLegacyKind,
    },
    legacy_telegram_peer_recovery::{
        propose_legacy_telegram_peer, PeerRecoveryDecision, TelegramConversationFacts,
        TelegramMessageFacts,
    },
    workspace_eligibility_candidate::{
        propose_legacy_workspace_eligibility, ChatPolicyScope, ConversationEligibilityFacts,
        DefaultFacts, EligibilityCandidateDecision, EligibilityPhaseFacts, RuleFacts,
        UncommittableEligibilityCandidate, WorkspaceEventFacts,
    },
};
use std::collections::{BTreeMap, BTreeSet};
use userio_core::{HistoricalKeyFacts, HistoricalKeyProjectionError};

pub(crate) struct WorkspacePolicyChatFacts<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) current_key: &'a str,
    pub(crate) source: &'a str,
    pub(crate) account_ref: &'a str,
    pub(crate) peer_id: &'a str,
    pub(crate) sender: &'a str,
    pub(crate) kind: &'a str,
}

/// Projected facts, not an actual or authoritative writer snapshot.
pub(crate) struct WorkspacePolicyProposalSnapshot<'a> {
    pub(crate) phase: EligibilityPhaseFacts,
    pub(crate) conversations: &'a [WorkspacePolicyChatFacts<'a>],
    pub(crate) messages: &'a [TelegramMessageFacts<'a>],
    pub(crate) events: &'a [WorkspaceEventFacts<'a>],
    pub(crate) exclusions: &'a [ChatPolicyScope<'a>],
    pub(crate) rules: &'a [RuleFacts<'a>],
    pub(crate) defaults: &'a [DefaultFacts<'a>],
    pub(crate) observed_telegram_order: &'a [&'a str],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PolicyCompositionError {
    ForeignOwner,
    DuplicateIdentity,
    PeerProposalRefused,
    KindProposalRefused,
    KeyProposalRefused(HistoricalKeyProjectionError),
    KeySnapshotMismatch,
    EligibilityProposalRefused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PolicyCompositionBlocker {
    MissingVerifiedWriterOwner,
    MissingCompleteWriterSnapshot,
    MissingObservedOrderProof,
    MissingPolicyEligibilityProof,
    MissingMarkerProof,
}
const MISSING: [PolicyCompositionBlocker; 5] = [
    PolicyCompositionBlocker::MissingVerifiedWriterOwner,
    PolicyCompositionBlocker::MissingCompleteWriterSnapshot,
    PolicyCompositionBlocker::MissingObservedOrderProof,
    PolicyCompositionBlocker::MissingPolicyEligibilityProof,
    PolicyCompositionBlocker::MissingMarkerProof,
];

pub(crate) struct UncommittableChatProposal<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) original_peer: &'a str,
    pub(crate) proposed_peer: &'a str,
    pub(crate) original_kind: &'a str,
    pub(crate) proposed_kind: &'a str,
    pub(crate) original_key: &'a str,
    pub(crate) proposed_key: String,
    pub(crate) legacy_ambiguity_observed: bool,
}
pub(crate) struct UncommittableWorkspacePolicyProposal<'a> {
    pub(crate) marker_skip_fact: bool,
    pub(crate) chats: Vec<UncommittableChatProposal<'a>>,
    pub(crate) events: Vec<UncommittableEligibilityCandidate<'a>>,
    pub(crate) missing: [PolicyCompositionBlocker; 5],
}

struct WorkingChat<'a> {
    original: &'a WorkspacePolicyChatFacts<'a>,
    peer: &'a str,
    kind: &'a str,
}

/// The legacy marker precondition precedes row recovery; the projected
/// marker bit is not proof of actual durable state. The remaining stages
/// simulate only metadata in memory, and reject any unsupported input.
pub(crate) fn compose_workspace_policy_proposals<'a>(
    owner: &ExistingBootstrapObservation<'_>,
    snapshot: &WorkspacePolicyProposalSnapshot<'a>,
) -> Result<UncommittableWorkspacePolicyProposal<'a>, PolicyCompositionError> {
    use PolicyCompositionError::*;
    if snapshot.phase.marker_present {
        return Ok(UncommittableWorkspacePolicyProposal {
            marker_skip_fact: true,
            chats: Vec::new(),
            events: Vec::new(),
            missing: MISSING,
        });
    }
    let owner_id = owner.configured_facts().user_id();
    // Coherent single-owner projections and source key cardinality. A row
    // label does not itself prove a complete or current writer snapshot.
    let mut ids = BTreeSet::new();
    for row in snapshot.conversations {
        if row.owner_id != owner_id {
            return Err(ForeignOwner);
        }
        if !ids.insert(row.conversation_id) {
            return Err(DuplicateIdentity);
        }
    }
    let mut message_ids = BTreeSet::new();
    for row in snapshot.messages {
        if row.owner_id != owner_id {
            return Err(ForeignOwner);
        }
        if !message_ids.insert((row.source, row.message_id)) {
            return Err(DuplicateIdentity);
        }
    }
    let mut event_ids = BTreeSet::new();
    for row in snapshot.events {
        if row.owner_id != owner_id {
            return Err(ForeignOwner);
        }
        if !event_ids.insert((row.source, row.message_id)) {
            return Err(DuplicateIdentity);
        }
    }
    let mut exclusions = BTreeMap::new();
    for &row in snapshot.exclusions {
        if row.owner_id != owner_id {
            return Err(ForeignOwner);
        }
        if exclusions.insert(row.conversation_id, row).is_some() {
            return Err(DuplicateIdentity);
        }
    }
    let mut rules = BTreeMap::new();
    for &row in snapshot.rules {
        if row.scope.owner_id != owner_id {
            return Err(ForeignOwner);
        }
        if rules.insert(row.scope.conversation_id, row).is_some() {
            return Err(DuplicateIdentity);
        }
    }
    let mut defaults = BTreeMap::new();
    for &row in snapshot.defaults {
        if row.owner_id != owner_id {
            return Err(ForeignOwner);
        }
        if defaults.insert(row.kind, row).is_some() {
            return Err(DuplicateIdentity);
        }
    }

    // All peer proposals precede all classification proposals, matching
    // the two global legacy stages rather than an interleaved per-row pass.
    let mut working = Vec::new();
    for row in snapshot.conversations {
        let facts = TelegramConversationFacts {
            owner_id: row.owner_id,
            conversation_id: row.conversation_id,
            source: row.source,
            peer_id: row.peer_id,
        };
        let peer = match propose_legacy_telegram_peer(owner, &facts, snapshot.messages) {
            PeerRecoveryDecision::NoChange => row.peer_id,
            PeerRecoveryDecision::Proposed(proposal) => proposal.proposed_peer_id,
            _ => return Err(PeerProposalRefused),
        };
        working.push(WorkingChat {
            original: row,
            peer,
            kind: row.kind,
        });
    }
    for row in &mut working {
        let facts = ConversationKindFacts {
            owner_id: row.original.owner_id,
            conversation_id: row.original.conversation_id,
            source: row.original.source,
            peer_id: row.peer,
            sender: row.original.sender,
            conversation_kind: row.kind,
        };
        row.kind = match propose_legacy_conversation_kind(owner, &facts) {
            KindProposalDecision::NoChange => row.kind,
            KindProposalDecision::Proposed(proposal) => match proposal.proposed_kind {
                ProposedLegacyKind::Direct => "direct",
                ProposedLegacyKind::Group => "group",
            },
            _ => return Err(KindProposalRefused),
        };
    }

    let rows = working
        .iter()
        .map(|row| HistoricalKeyFacts {
            owner: row.original.owner_id,
            id: row.original.conversation_id,
            current_key: row.original.current_key,
            source: row.original.source,
            account_ref: row.original.account_ref,
            peer_id: row.peer,
            sender: row.original.sender,
            current_kind: row.kind,
        })
        .collect::<Vec<_>>();
    let keys = propose_retained_historical_keys(owner, &rows, snapshot.observed_telegram_order)
        .map_err(KeyProposalRefused)?;
    if keys.proposals().len() != working.len() {
        return Err(KeySnapshotMismatch);
    }
    let mut chats = Vec::new();
    let mut chat_index = BTreeMap::new();
    for (row, key) in working.into_iter().zip(keys.proposals()) {
        if key.owner != row.original.owner_id
            || key.id != row.original.conversation_id
            || key.original_key != row.original.current_key
        {
            return Err(KeySnapshotMismatch);
        }
        let ambiguity = key.legacy_ambiguity_observed;
        // Ambiguity would mark the kind unknown and establish an exclusion
        // in legacy. Represent those consequences only inside this proposal;
        // no exclusion row or key is actually persisted.
        let kind = if ambiguity { "unknown" } else { row.kind };
        chat_index.insert(row.original.conversation_id, chats.len());
        chats.push(UncommittableChatProposal {
            owner_id: row.original.owner_id,
            conversation_id: row.original.conversation_id,
            original_peer: row.original.peer_id,
            proposed_peer: row.peer,
            original_kind: row.original.kind,
            proposed_kind: kind,
            original_key: row.original.current_key,
            proposed_key: key.proposed_key.clone(),
            legacy_ambiguity_observed: ambiguity,
        });
    }

    let mut events = Vec::new();
    for event in snapshot.events {
        let conversation = chat_index.get(event.conversation_id).map(|&index| {
            let chat = &chats[index];
            let exclusion = if chat.legacy_ambiguity_observed {
                Some(ChatPolicyScope {
                    owner_id: chat.owner_id,
                    conversation_id: chat.conversation_id,
                })
            } else {
                exclusions.get(chat.conversation_id).copied()
            };
            ConversationEligibilityFacts {
                owner_id: chat.owner_id,
                conversation_id: chat.conversation_id,
                kind: chat.proposed_kind,
                exclusion,
                rule: rules.get(chat.conversation_id).copied(),
                default: defaults.get(chat.proposed_kind).copied(),
            }
        });
        match propose_legacy_workspace_eligibility(
            owner,
            snapshot.phase,
            event,
            conversation.as_ref(),
        ) {
            EligibilityCandidateDecision::NoChange => {}
            EligibilityCandidateDecision::Proposed(proposal) => events.push(proposal),
            _ => return Err(EligibilityProposalRefused),
        }
    }
    Ok(UncommittableWorkspacePolicyProposal {
        marker_skip_fact: false,
        chats,
        events,
        missing: MISSING,
    })
}

#[cfg(test)]
#[path = "workspace_policy_proposal_compose_tests.rs"]
mod tests;
