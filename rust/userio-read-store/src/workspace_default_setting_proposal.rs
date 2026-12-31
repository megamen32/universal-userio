//! Existing legacy workspace.policy.set_default preparation. No SQL execution,
//! policy grant, worker, event dispatch, or write admission. A future admitted
//! writer must recheck the same owner, gate and prior revision in its own
//! transaction before using any candidate. No queued event is reactivated.
use crate::AdmittedOwner;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RequestedStep {
    Upsert,
    RetireDenied,
    RetireBot,
    BumpRevision,
}

impl RequestedStep {
    /// Fixed legacy source; these statements are not invoked here.
    pub(crate) fn sql(self) -> &'static str {
        match self {
            Self::Upsert => include_str!("workspace_default_upsert.sql"),
            Self::RetireDenied => include_str!("workspace_default_retire.sql"),
            Self::RetireBot => include_str!("workspace_default_retire_bot.sql"),
            Self::BumpRevision => include_str!("workspace_default_bump.sql"),
        }
    }
}

/// A caller with the existing send gate must supply its same-owner observation.
/// None means unavailable, never an implicit allow or revision zero.
pub(crate) struct ObservedDefault<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) send_gate: Option<bool>,
    pub(crate) revision: Option<i64>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ProposalError {
    ForeignObservation,
    SendDisabled,
    SendUnverified,
    KindRequired,
    KindUnsupported,
    Enabled,
    InvalidRevision,
    InvalidTime,
}

#[derive(Debug)]
pub(crate) struct DefaultSettingProposal {
    pub(crate) owner_id: String,
    pub(crate) conversation_kind: String,
    pub(crate) enabled: bool,
    pub(crate) prior_revision: i64,
    pub(crate) next_revision: i64,
    pub(crate) updated_at: f64,
    pub(crate) revision_updated_at: f64,
    pub(crate) steps: Vec<RequestedStep>,
}

pub(crate) fn propose(
    owner: &AdmittedOwner<'_>,
    observed: &ObservedDefault<'_>,
    args: &Value,
    now: f64,
    revision_now: f64,
) -> Result<DefaultSettingProposal, ProposalError> {
    if observed.owner_id != owner.user_id() {
        return Err(ProposalError::ForeignObservation);
    }
    match observed.send_gate {
        Some(true) => {}
        Some(false) => return Err(ProposalError::SendDisabled),
        None => return Err(ProposalError::SendUnverified),
    }
    // Same required-string trimming and exact five supported kinds as MCP.
    let kind = args
        .get("conversation_kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(ProposalError::KindRequired)?;
    super::kind(kind).map_err(|_| ProposalError::KindUnsupported)?;
    let enabled = args
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or(ProposalError::Enabled)?;
    let prior_revision = observed
        .revision
        .filter(|r| *r >= 0)
        .ok_or(ProposalError::InvalidRevision)?;
    let next_revision = prior_revision
        .checked_add(1)
        .ok_or(ProposalError::InvalidRevision)?;
    if !now.is_finite() || !revision_now.is_finite() {
        return Err(ProposalError::InvalidTime);
    }
    // Always retire effective denies, even for an enabling change. Explicit
    // allows survive except for exclusion or the separate bot-sender veto.
    let mut steps = vec![RequestedStep::Upsert, RequestedStep::RetireDenied];
    if kind == "telegram_bot" && !enabled {
        steps.push(RequestedStep::RetireBot);
    }
    steps.push(RequestedStep::BumpRevision);
    Ok(DefaultSettingProposal {
        owner_id: owner.user_id().to_owned(),
        conversation_kind: kind.to_owned(),
        enabled,
        prior_revision,
        next_revision,
        updated_at: now,
        revision_updated_at: revision_now,
        steps,
    })
}

#[allow(dead_code)]
#[path = "workspace_default_effect.rs"]
pub(crate) mod effect;
