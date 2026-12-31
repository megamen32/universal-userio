//! Exact final eligibility calculation in legacy workspace policy migration.
//! Only a retained read-only configured owner observation and separately
//! projected same-owner facts are consumed. No policy permission, admission,
//! eligibility effect, exclusion creation, dispatch, marker or write.

use crate::configured_owner_principal::earliest_owner_bootstrap_observation::ExistingBootstrapObservation;

#[derive(Clone, Copy)]
pub(crate) struct EligibilityPhaseFacts {
    pub(crate) marker_present: bool,
    pub(crate) eligible_added: bool,
}

pub(crate) struct WorkspaceEventFacts<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) eligible: i64,
}

#[derive(Clone, Copy)]
pub(crate) struct ChatPolicyScope<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
}
#[derive(Clone, Copy)]
pub(crate) struct RuleFacts<'a> {
    pub(crate) scope: ChatPolicyScope<'a>,
    pub(crate) action: &'a str,
}
#[derive(Clone, Copy)]
pub(crate) struct DefaultFacts<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) kind: &'a str,
    // Preserve the actual SQL integer predicate, not truthiness.
    pub(crate) enabled: i64,
}

pub(crate) struct ConversationEligibilityFacts<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) kind: &'a str,
    pub(crate) exclusion: Option<ChatPolicyScope<'a>>,
    pub(crate) rule: Option<RuleFacts<'a>>,
    pub(crate) default: Option<DefaultFacts<'a>>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum EligibilityBlocker {
    MissingVerifiedWriterOwner,
    MissingCompleteWriterSnapshot,
    MissingPolicyEligibilityProof,
}

#[derive(Eq, PartialEq)]
pub(crate) struct UncommittableEligibilityCandidate<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) source: &'a str,
    pub(crate) message_id: &'a str,
    pub(crate) expected_eligible: i64,
    pub(crate) proposed_eligible: i64,
    pub(crate) blocked: [EligibilityBlocker; 3],
}

#[derive(Eq, PartialEq)]
pub(crate) enum EligibilityCandidateDecision<'a> {
    NoChange,
    OwnerMismatch,
    ScopeMismatch,
    MalformedMetadata,
    Proposed(UncommittableEligibilityCandidate<'a>),
}

/// Legacy executes the non-direct zeroing first, then its distinct
/// positive predicate only when the eligible column was newly added.
/// An existing marker skips both. The numerical result below is a
/// hypothetical migration value, never an actual permission to consume,
/// deliver or act on a workspace event.
pub(crate) fn propose_legacy_workspace_eligibility<'a>(
    owner: &ExistingBootstrapObservation<'_>,
    phase: EligibilityPhaseFacts,
    event: &WorkspaceEventFacts<'a>,
    conversation: Option<&ConversationEligibilityFacts<'a>>,
) -> EligibilityCandidateDecision<'a> {
    use EligibilityCandidateDecision::*;
    if owner.configured_facts().user_id() != event.owner_id {
        return OwnerMismatch;
    }
    if [
        event.owner_id,
        event.conversation_id,
        event.source,
        event.message_id,
    ]
    .iter()
    .any(|value| value.is_empty() || value.contains('\0'))
    {
        return MalformedMetadata;
    }
    if phase.marker_present {
        return NoChange;
    }
    if phase.eligible_added && event.eligible != 0 {
        // Newly added rows have default zero before either migration formula.
        return MalformedMetadata;
    }
    let Some(conversation) = conversation else {
        return NoChange;
    };
    if event.owner_id != conversation.owner_id {
        return OwnerMismatch;
    }
    if event.conversation_id != conversation.conversation_id {
        return ScopeMismatch;
    }
    if conversation.kind.contains('\0') {
        return MalformedMetadata;
    }
    let same_chat = |scope: ChatPolicyScope<'_>| {
        scope.owner_id == event.owner_id && scope.conversation_id == event.conversation_id
    };
    if conversation
        .exclusion
        .is_some_and(|scope| !same_chat(scope))
        || conversation.rule.is_some_and(|rule| !same_chat(rule.scope))
        || conversation.default.is_some_and(|default| {
            default.owner_id != event.owner_id || default.kind != conversation.kind
        })
    {
        return ScopeMismatch;
    }
    if conversation
        .rule
        .is_some_and(|rule| rule.action.contains('\0'))
    {
        return MalformedMetadata;
    }
    let mut proposed = if conversation.kind != "direct" {
        0
    } else {
        event.eligible
    };
    if phase.eligible_added {
        let action = conversation.rule.map(|rule| rule.action);
        let default_is_one = conversation
            .default
            .map(|default| default.enabled == 1)
            .unwrap_or(conversation.kind == "direct");
        // Preserve the actual legacy SQL, even the explicit non-direct
        // allow branch. This calculation is intentionally not a grant or
        // a substitute for the real, separately verified policy machinery.
        let legacy_positive = conversation.exclusion.is_none()
            && (action == Some("allow")
                || (action.unwrap_or("inherit") == "inherit" && default_is_one));
        if legacy_positive {
            proposed = 1;
        }
    }
    if proposed == event.eligible {
        return NoChange;
    }
    Proposed(UncommittableEligibilityCandidate {
        owner_id: event.owner_id,
        conversation_id: event.conversation_id,
        source: event.source,
        message_id: event.message_id,
        expected_eligible: event.eligible,
        proposed_eligible: proposed,
        blocked: [
            EligibilityBlocker::MissingVerifiedWriterOwner,
            EligibilityBlocker::MissingCompleteWriterSnapshot,
            EligibilityBlocker::MissingPolicyEligibilityProof,
        ],
    })
}

#[cfg(test)]
#[path = "workspace_eligibility_candidate_tests.rs"]
mod tests;
