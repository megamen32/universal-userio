//! Existing per-chat policy set source, dormant until an actual admitted writer
//! can provide coherent same-owner observations, recheck and commit.
//! Plans include legacy irreversible retirement only, never queued activation.
use crate::AdmittedOwner;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Step {
    DeleteRule,
    DeleteExclusion,
    UpsertRule,
    UpsertExclusion,
    Retire,
    Bump,
}

impl Step {
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::DeleteRule => include_str!("workspace_chat_setting_delete_rule.sql"),
            Self::DeleteExclusion => include_str!("workspace_chat_setting_delete_exclusion.sql"),
            Self::UpsertRule => include_str!("workspace_chat_setting_upsert_rule.sql"),
            Self::UpsertExclusion => include_str!("workspace_chat_setting_upsert_exclusion.sql"),
            Self::Retire => include_str!("workspace_chat_setting_retire.sql"),
            Self::Bump => include_str!("workspace_default_bump.sql"),
        }
    }
}

/// A verified writer must eventually produce these facts together. This does
/// not query, resolve, admit, or authorize. Terminal proof is required because
/// the legacy retirement and display paths resolve again.
pub(crate) struct ObservedChat<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) send_gate: Option<bool>,
    pub(crate) requested_id: &'a str,
    pub(crate) canonical_id: &'a str,
    pub(crate) terminal_alias_verified: bool,
    pub(crate) source: &'a str,
    pub(crate) default_enabled: Option<bool>,
    pub(crate) revision: Option<i64>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ProposalError {
    ForeignObservation,
    SendDisabled,
    SendUnverified,
    Conversation,
    Action,
    Reason,
    InvalidObservation,
    InvalidTime,
}

#[derive(Debug)]
pub(crate) struct ChatSettingProposal {
    pub(crate) owner_id: String,
    pub(crate) canonical_id: String,
    pub(crate) source: String,
    pub(crate) action: String,
    pub(crate) reason: String,
    pub(crate) prior_revision: i64,
    pub(crate) next_revision: i64,
    pub(crate) updated_at: f64,
    pub(crate) revision_updated_at: f64,
    pub(crate) steps: Vec<Step>,
}

fn trim(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
}

pub(crate) fn propose(
    owner: &AdmittedOwner<'_>,
    observed: &ObservedChat<'_>,
    args: &Value,
    now: f64,
    revision_now: f64,
) -> Result<ChatSettingProposal, ProposalError> {
    if observed.owner_id != owner.user_id() {
        return Err(ProposalError::ForeignObservation);
    }
    match observed.send_gate {
        Some(true) => {}
        Some(false) => return Err(ProposalError::SendDisabled),
        None => return Err(ProposalError::SendUnverified),
    }
    propose_admitted_settings(owner,observed,args,now,revision_now)
}

/// Only the existing local SPA boolean settings operation uses this planner.
/// It does not have or mint a send/read grant; the actual direct writer
/// admission precedes it and the route supplies the fixed action/reason.
pub(super) fn propose_web_settings(
    owner:&AdmittedOwner<'_>,observed:&ObservedChat<'_>,args:&Value,now:f64,revision_now:f64,
)->Result<ChatSettingProposal,ProposalError>{
    if observed.send_gate.is_some()||!matches!(args.get("action").and_then(Value::as_str),Some("allow"|"ignore")){
        return Err(ProposalError::InvalidObservation);
    }
    propose_admitted_settings(owner,observed,args,now,revision_now)
}
fn propose_admitted_settings(
    owner:&AdmittedOwner<'_>,observed:&ObservedChat<'_>,args:&Value,now:f64,revision_now:f64,
)->Result<ChatSettingProposal,ProposalError>{
    if observed.owner_id!=owner.user_id(){return Err(ProposalError::ForeignObservation);}
    let requested = args
        .get("conversation_id")
        .and_then(Value::as_str)
        .map(trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 128)
        .ok_or(ProposalError::Conversation)?;
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .map(trim)
        .filter(|s| matches!(*s, "ignore" | "allow" | "inherit"))
        .ok_or(ProposalError::Action)?;
    let reason = match args.get("reason") {
        None | Some(Value::Null) => "",
        Some(Value::String(s)) => trim(s),
        _ => return Err(ProposalError::Reason),
    };
    if reason.chars().count() > 500 {
        return Err(ProposalError::Reason);
    }
    let canonical = observed.canonical_id;
    if observed.requested_id != requested
        || !observed.terminal_alias_verified
        || canonical.is_empty()
        || canonical.chars().count() > 128
        || trim(canonical) != canonical
    {
        return Err(ProposalError::InvalidObservation);
    }
    let prior_revision = observed
        .revision
        .filter(|r| *r >= 0)
        .ok_or(ProposalError::InvalidObservation)?;
    let next_revision = prior_revision
        .checked_add(1)
        .ok_or(ProposalError::InvalidObservation)?;
    if !now.is_finite() || !revision_now.is_finite() {
        return Err(ProposalError::InvalidTime);
    }
    let mut steps = match action {
        "inherit" => vec![Step::DeleteRule, Step::DeleteExclusion],
        "allow" => vec![Step::UpsertRule, Step::DeleteExclusion],
        "ignore" => vec![Step::UpsertRule, Step::UpsertExclusion],
        _ => return Err(ProposalError::Action),
    };
    // Preserve legacy exact retirement predicate: ignore always; inherit
    // only when the observed category default is false; allow never replays.
    if action == "ignore"
        || (action == "inherit"
            && !observed
                .default_enabled
                .ok_or(ProposalError::InvalidObservation)?)
    {
        steps.push(Step::Retire);
    }
    steps.push(Step::Bump);
    Ok(ChatSettingProposal {
        owner_id: owner.user_id().to_owned(),
        canonical_id: canonical.to_owned(),
        source: observed.source.to_owned(),
        action: action.to_owned(),
        reason: reason.to_owned(),
        prior_revision,
        next_revision,
        updated_at: now,
        revision_updated_at: revision_now,
        steps,
    })
}

#[allow(dead_code)]
#[path = "workspace_chat_setting_effect.rs"]
pub(crate) mod effect;
