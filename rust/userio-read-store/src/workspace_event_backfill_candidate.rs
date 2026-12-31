//! Exact distinct legacy constructor workspace event backfill candidate rule.
//! A retained configured read-only owner and projected fictional metadata
//! cannot certify the global backfill snapshot, marker, sequence, policy, or
//! writer. No event insertion, eligibility effect or dispatch is activated.

use crate::{
    configured_owner_principal::earliest_owner_bootstrap_observation::ExistingBootstrapObservation,
    workspace_eligibility_candidate::{ChatPolicyScope, ConversationEligibilityFacts},
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct BackfillMessageFacts<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) direction: &'a str,
    pub(crate) received_at: f64,
    pub(crate) rowid: i64,
}

pub(crate) struct ExistingWorkspaceEventKey<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
}

/// Same-owner projected facts only. Missing rows may not be interpreted
/// as a complete authoritative catalogue or policy snapshot.
pub(crate) struct WorkspaceBackfillSnapshot<'a> {
    pub(crate) marker_present: bool,
    pub(crate) messages: &'a [BackfillMessageFacts<'a>],
    pub(crate) conversations: &'a [ConversationEligibilityFacts<'a>],
    pub(crate) existing_events: &'a [ExistingWorkspaceEventKey<'a>],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BackfillCandidateError {
    ForeignOwner,
    ScopeMismatch,
    DuplicateIdentity,
    MalformedMetadata,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BackfillBlocker {
    MissingGlobalWriterCustody,
    MissingAllOwnerQueueSnapshot,
    MissingMarkerProof,
    MissingPolicyEligibilityProof,
    MissingInsertAndSequenceProof,
}
const MISSING: [BackfillBlocker; 5] = [
    BackfillBlocker::MissingGlobalWriterCustody,
    BackfillBlocker::MissingAllOwnerQueueSnapshot,
    BackfillBlocker::MissingMarkerProof,
    BackfillBlocker::MissingPolicyEligibilityProof,
    BackfillBlocker::MissingInsertAndSequenceProof,
];

/// Describes a candidate row, with the original message ordering tuple.
/// No workspace sequence or eligibility permission is assigned to it.
pub(crate) struct UncommittableWorkspaceEventCandidate<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) message_received_at: f64,
    pub(crate) message_rowid: i64,
    pub(crate) hypothetical_eligible: i64,
}

pub(crate) struct UncommittableWorkspaceBackfill<'a> {
    pub(crate) marker_skip_fact: bool,
    pub(crate) candidates: Vec<UncommittableWorkspaceEventCandidate<'a>>,
    pub(crate) missing: [BackfillBlocker; 5],
}

fn valid_key(value: &str) -> bool {
    !value.is_empty() && !value.contains('\0')
}

/// Legacy constructor backfill has a distinct CASE from the earlier policy
/// migration positive formula. In particular an unrecognized action falls
/// back to the default here. This literal numeric candidate is not a grant.
fn legacy_candidate_value(conversation: &ConversationEligibilityFacts<'_>) -> i64 {
    let action = conversation.rule.map(|rule| rule.action);
    if conversation.exclusion.is_some() || action == Some("ignore") {
        0
    } else if action == Some("allow")
        || conversation
            .default
            .map(|default| default.enabled == 1)
            .unwrap_or(conversation.kind == "direct")
    {
        1
    } else {
        0
    }
}

/// Preserve incoming-only inner join, existing event unique-key ignore,
/// and the exact message received_at,rowid order. The order here is only
/// a same-owner subsequence; a global event sequence remains unproved.
pub(crate) fn propose_workspace_event_backfill<'a>(
    owner: &ExistingBootstrapObservation<'_>,
    snapshot: &WorkspaceBackfillSnapshot<'a>,
) -> Result<UncommittableWorkspaceBackfill<'a>, BackfillCandidateError> {
    use BackfillCandidateError::*;
    if snapshot.marker_present {
        return Ok(UncommittableWorkspaceBackfill {
            marker_skip_fact: true,
            candidates: Vec::new(),
            missing: MISSING,
        });
    }
    let owner_id = owner.configured_facts().user_id();
    let mut conversations = BTreeMap::new();
    for conversation in snapshot.conversations {
        if conversation.owner_id != owner_id {
            return Err(ForeignOwner);
        }
        if !valid_key(conversation.conversation_id) || conversation.kind.contains('\0') {
            return Err(MalformedMetadata);
        }
        let same_chat = |scope: ChatPolicyScope<'_>| {
            scope.owner_id == owner_id && scope.conversation_id == conversation.conversation_id
        };
        if conversation
            .exclusion
            .is_some_and(|scope| !same_chat(scope))
            || conversation.rule.is_some_and(|rule| !same_chat(rule.scope))
            || conversation.default.is_some_and(|default| {
                default.owner_id != owner_id || default.kind != conversation.kind
            })
        {
            return Err(ScopeMismatch);
        }
        if conversation
            .rule
            .is_some_and(|rule| rule.action.contains('\0'))
        {
            return Err(MalformedMetadata);
        }
        if conversations
            .insert(conversation.conversation_id, conversation)
            .is_some()
        {
            return Err(DuplicateIdentity);
        }
    }
    let mut existing = BTreeSet::new();
    for event in snapshot.existing_events {
        if event.owner_id != owner_id {
            return Err(ForeignOwner);
        }
        if !valid_key(event.source) || !valid_key(event.message_id) {
            return Err(MalformedMetadata);
        }
        if !existing.insert((event.source, event.message_id)) {
            return Err(DuplicateIdentity);
        }
    }
    let mut message_keys = BTreeSet::new();
    let mut rowids = BTreeSet::new();
    let mut matched = Vec::new();
    for message in snapshot.messages {
        if message.owner_id != owner_id {
            return Err(ForeignOwner);
        }
        if ![message.source, message.message_id, message.conversation_id]
            .iter()
            .all(|value| valid_key(value))
        {
            return Err(MalformedMetadata);
        }
        if !message_keys.insert((message.source, message.message_id))
            || !rowids.insert(message.rowid)
        {
            return Err(DuplicateIdentity);
        }
        if message.direction != "incoming" {
            continue;
        }
        if !message.received_at.is_finite() {
            return Err(MalformedMetadata);
        }
        if existing.contains(&(message.source, message.message_id)) {
            continue;
        }
        let Some(conversation) = conversations.get(message.conversation_id) else {
            continue;
        };
        matched.push((message, *conversation));
    }
    // Finite SQLite REAL values compare numerically (including signed zero),
    // then the unique source rowid breaks timestamp ties.
    matched.sort_by(|(left, _), (right, _)| {
        left.received_at
            .partial_cmp(&right.received_at)
            .expect("finite projected timestamps")
            .then_with(|| left.rowid.cmp(&right.rowid))
    });
    let candidates = matched
        .into_iter()
        .map(
            |(message, conversation)| UncommittableWorkspaceEventCandidate {
                owner_id: message.owner_id,
                source: message.source,
                message_id: message.message_id,
                conversation_id: message.conversation_id,
                message_received_at: message.received_at,
                message_rowid: message.rowid,
                hypothetical_eligible: legacy_candidate_value(conversation),
            },
        )
        .collect();
    Ok(UncommittableWorkspaceBackfill {
        marker_skip_fact: false,
        candidates,
        missing: MISSING,
    })
}

#[cfg(test)]
#[path = "workspace_event_backfill_candidate_tests.rs"]
mod tests;
