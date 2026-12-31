//! Existing exclusion add/remove source preparation, no executor or grant.
//! A future admitted writer must recheck the owner, resolved target, observed
//! send gate, precondition and revision in its own transaction. Candidate
//! steps are not a success or readback receipt.
use crate::AdmittedOwner;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Operation {
    Add,
    Remove,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    RefreshExclusion,
    IgnoreRule,
    Retire,
    DeleteExclusion,
    DeleteIgnoreRule,
    Bump,
    ConfirmPresent,
    ConfirmAbsent,
}

impl Step {
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::RefreshExclusion => include_str!("workspace_exclusion_add_upsert.sql"),
            Self::IgnoreRule => include_str!("workspace_exclusion_add_ignore_rule.sql"),
            Self::Retire => include_str!("workspace_chat_setting_retire.sql"),
            Self::DeleteExclusion => include_str!("workspace_chat_setting_delete_exclusion.sql"),
            Self::DeleteIgnoreRule => include_str!("workspace_exclusion_remove_ignore_rule.sql"),
            Self::Bump => include_str!("workspace_default_bump.sql"),
            Self::ConfirmPresent | Self::ConfirmAbsent => {
                include_str!("workspace_exclusions_read.sql")
            }
        }
    }
}

/// A coherent existing same-owner observation is required, not constructed by
/// this module. Remove can operate on an orphaned exclusion or absent row;
/// absence of its observation is distinct from observed absence.
pub(crate) struct ObservedExclusion<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) send_gate: Option<bool>,
    pub(crate) requested_id: &'a str,
    pub(crate) resolved_id: &'a str,
    pub(crate) terminal_alias_verified: bool,
    pub(crate) source: Option<&'a str>,
    pub(crate) exclusion_present: Option<bool>,
    pub(crate) revision: Option<i64>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ProposalError {
    ForeignObservation,
    SendDisabled,
    SendUnverified,
    Conversation,
    Reason,
    MissingConversation,
    InvalidObservation,
    InvalidTime,
}

#[derive(Debug)]
pub(crate) struct ExclusionProposal {
    pub(crate) owner_id: String,
    pub(crate) resolved_id: String,
    pub(crate) source: Option<String>,
    pub(crate) reason: String,
    pub(crate) prior_revision: Option<i64>,
    pub(crate) next_revision: Option<i64>,
    pub(crate) updated_at: f64,
    pub(crate) revision_updated_at: f64,
    /// Expected actual delete rowcount > 0, not a result; actual transaction
    /// must verify it and bump only if a row was actually removed. Both paths
    /// must still confirm the post-commit scoped absence.
    pub(crate) expected_removal: Option<bool>,
    pub(crate) steps: Vec<Step>,
}

fn trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

pub(crate) fn propose(
    owner: &AdmittedOwner<'_>,
    observed: &ObservedExclusion<'_>,
    operation: Operation,
    args: &Value,
    now: f64,
    revision_now: f64,
) -> Result<ExclusionProposal, ProposalError> {
    if observed.owner_id != owner.user_id() {
        return Err(ProposalError::ForeignObservation);
    }
    match observed.send_gate {
        Some(true) => {}
        Some(false) => return Err(ProposalError::SendDisabled),
        None => return Err(ProposalError::SendUnverified),
    }
    let requested = args
        .get("conversation_id")
        .and_then(Value::as_str)
        .map(trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 128)
        .ok_or(ProposalError::Conversation)?;
    let resolved = observed.resolved_id;
    if observed.requested_id != requested
        || resolved.is_empty()
        || trim(resolved) != resolved
        || resolved.chars().count() > 128
    {
        return Err(ProposalError::InvalidObservation);
    }
    let mut reason = "";
    let mut expected_removal = None;
    let (mut steps, bump, confirm) = match operation {
        Operation::Add => {
            reason = match args.get("reason") {
                None | Some(Value::Null) => "",
                Some(Value::String(s)) => trim(s),
                _ => return Err(ProposalError::Reason),
            };
            if reason.chars().count() > 500 {
                return Err(ProposalError::Reason);
            }
            if observed.source.is_none() {
                return Err(ProposalError::MissingConversation);
            }
            // Add retirement resolves again; refuse unresolved alias chains.
            if !observed.terminal_alias_verified {
                return Err(ProposalError::InvalidObservation);
            }
            (
                vec![Step::RefreshExclusion, Step::IgnoreRule, Step::Retire],
                true,
                Step::ConfirmPresent,
            )
        }
        Operation::Remove => {
            // Legacy remove intentionally does NOT require a conversation row.
            // It removes only the scoped ignore rule, even if exclusion absent.
            let removed = observed
                .exclusion_present
                .ok_or(ProposalError::InvalidObservation)?;
            expected_removal = Some(removed);
            (
                vec![Step::DeleteExclusion, Step::DeleteIgnoreRule],
                removed,
                Step::ConfirmAbsent,
            )
        }
    };
    if observed.revision.is_some_and(|r| r < 0) {
        return Err(ProposalError::InvalidObservation);
    }
    let next_revision = if bump {
        let n = observed
            .revision
            .and_then(|r| r.checked_add(1))
            .ok_or(ProposalError::InvalidObservation)?;
        steps.push(Step::Bump);
        Some(n)
    } else {
        observed.revision
    };
    if (operation == Operation::Add && !now.is_finite()) || (bump && !revision_now.is_finite()) {
        return Err(ProposalError::InvalidTime);
    }
    steps.push(confirm);
    Ok(ExclusionProposal {
        owner_id: owner.user_id().to_owned(),
        resolved_id: resolved.to_owned(),
        source: observed.source.map(str::to_owned),
        reason: reason.to_owned(),
        prior_revision: observed.revision,
        next_revision,
        updated_at: now,
        revision_updated_at: revision_now,
        expected_removal,
        steps,
    })
}

#[allow(dead_code)]
#[path = "workspace_exclusion_effect.rs"]
pub(crate) mod effect;
