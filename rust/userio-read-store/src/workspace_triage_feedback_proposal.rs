//! Existing owner feedback UPDATE source only. The real authenticated writer
//! must recheck the owner, send gate, principal-derived actor and completed
//! record in its transaction and require exactly one changed row.
//! This pure proposal itself produces no write or receipt. Its separate
//! private store effect verifies feedback metadata only, not the full legacy
//! triage projection, draft expiry/body, or ignore_chat policy continuation.
use crate::AdmittedOwner;
use serde_json::Value;

pub(crate) const FEEDBACK_UPDATE: &str = include_str!("workspace_triage_feedback_update.sql");

/// Coherent same-owner facts from the missing admitted writer. The actor is
/// the existing authenticated MCP principal's observed actor, never an input
/// argument or a principal minted here.
pub(crate) struct ObservedFeedback<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) send_gate: Option<bool>,
    pub(crate) event_seq: i64,
    pub(crate) request_id: &'a str,
    pub(crate) status: Option<&'a str>,
    pub(crate) actor: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PendingContinuation {
    /// Actual legacy workspace_triage readback is not available here.
    FeedbackReadback,
    /// Only after real feedback readback and exact event receipt can the
    /// existing per-chat ignore mutation be considered by its admitted writer.
    FeedbackThenEventAndChatRule,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ProposalError {
    ForeignObservation,
    SendDisabled,
    SendUnverified,
    Event,
    Request,
    Label,
    ActorUnverified,
    CompletedNotFound,
    InvalidTime,
}

#[derive(Debug)]
pub(crate) struct FeedbackProposal {
    pub(crate) owner_id: String,
    pub(crate) event_seq: i64,
    pub(crate) request_id: String,
    pub(crate) label: String,
    pub(crate) actor: String,
    pub(crate) feedback_at: f64,
    pub(crate) updated_at: f64,
    pub(crate) pending: PendingContinuation,
}

fn trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

pub(crate) fn propose(
    owner: &AdmittedOwner<'_>,
    observed: &ObservedFeedback<'_>,
    args: &Value,
    now: f64,
    updated_at: f64,
) -> Result<FeedbackProposal, ProposalError> {
    if observed.owner_id != owner.user_id() {
        return Err(ProposalError::ForeignObservation);
    }
    match observed.send_gate {
        Some(true) => {}
        Some(false) => return Err(ProposalError::SendDisabled),
        None => return Err(ProposalError::SendUnverified),
    }
    let event_seq = args
        .get("event_seq")
        .and_then(Value::as_i64)
        .filter(|n| *n > 0)
        .ok_or(ProposalError::Event)?;
    let request_id = args
        .get("request_id")
        .and_then(Value::as_str)
        .map(trim)
        .filter(|s| {
            (1..=128).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
        })
        .ok_or(ProposalError::Request)?;
    let label = args
        .get("label")
        .and_then(Value::as_str)
        .map(trim)
        .filter(|s| matches!(*s, "important" | "not_important" | "ignore_chat"))
        .ok_or(ProposalError::Label)?;
    // The existing MCP handler supplies mcp:<principal.username>; this
    // proposal validates the witnessed actor but never creates one.
    let actor = observed
        .actor
        .map(trim)
        .filter(|s| s.starts_with("mcp:") && s.len() > 4 && s.chars().count() <= 128)
        .ok_or(ProposalError::ActorUnverified)?;
    if observed.event_seq != event_seq
        || observed.request_id != request_id
        || observed.status != Some("completed")
    {
        return Err(ProposalError::CompletedNotFound);
    }
    if !now.is_finite() || !updated_at.is_finite() {
        return Err(ProposalError::InvalidTime);
    }
    // Even repeating identical feedback updates timestamps in the legacy
    // source. No feedback readback or policy effect is performed here.
    let pending = if label == "ignore_chat" {
        PendingContinuation::FeedbackThenEventAndChatRule
    } else {
        PendingContinuation::FeedbackReadback
    };
    Ok(FeedbackProposal {
        owner_id: owner.user_id().to_owned(),
        event_seq,
        request_id: request_id.to_owned(),
        label: label.to_owned(),
        actor: actor.to_owned(),
        feedback_at: now,
        updated_at,
        pending,
    })
}

#[path = "workspace_triage_feedback_store.rs"]
pub(crate) mod store;
