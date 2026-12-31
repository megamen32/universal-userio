//! Pure legacy triage-setting mutation preparation. Not a writer or capability grant.
//! The actual existing MCP send gate and same-owner coherent writer observation
//! are prerequisites; no such writer producer is constructed here.
use crate::AdmittedOwner;
use serde_json::Value;

pub(crate) const TRIAGE_SETTINGS_UPSERT: &str =
    include_str!("workspace_triage_setting_proposal.sql");

/// Already observed same-owner facts. None in current denotes observed absence,
/// not an unavailable lookup. An unavailable gate must remain None.
pub(crate) struct ObservedTriage<'a> {
    pub(crate) owner_id: &'a str,
    pub(crate) send_gate: Option<bool>,
    pub(crate) current: Option<&'a Value>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ProposalError {
    ForeignObservation,
    SendDisabled,
    SendUnverified,
    NoSettings,
    Enabled,
    Threshold,
    MinConfidence,
    InvalidCurrent,
    InvalidTime,
}

/// Candidate only. Not a success receipt. A future admitted writer must
/// recheck same owner, gate and prior row inside its own transaction before
/// applying the fixed statement; legacy updates bump even on equal values.
#[derive(Debug)]
pub(crate) struct TriageSettingProposal {
    pub(crate) owner_id: String,
    pub(crate) prior_revision: Option<i64>,
    pub(crate) enabled: bool,
    pub(crate) threshold: f64,
    pub(crate) min_confidence: f64,
    pub(crate) revision: i64,
    pub(crate) updated_at: f64,
}

fn probability(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| (0.0..=1.0).contains(n))
}

pub(crate) fn propose(
    owner: &AdmittedOwner<'_>,
    observed: &ObservedTriage<'_>,
    patch: &Value,
    now: f64,
) -> Result<TriageSettingProposal, ProposalError> {
    if observed.owner_id != owner.user_id() {
        return Err(ProposalError::ForeignObservation);
    }
    match observed.send_gate {
        Some(true) => {}
        Some(false) => return Err(ProposalError::SendDisabled),
        None => return Err(ProposalError::SendUnverified),
    }
    // Same three optional fields as the MCP handler. JSON null acts as None.
    let field = |key| patch.get(key).filter(|v| !v.is_null());
    let enabled = field("enabled");
    let threshold = field("threshold");
    let confidence = field("min_confidence");
    if enabled.is_none() && threshold.is_none() && confidence.is_none() {
        return Err(ProposalError::NoSettings);
    }
    let enabled = enabled
        .map(|v| v.as_bool().ok_or(ProposalError::Enabled))
        .transpose()?;
    let threshold = threshold
        .map(|v| probability(v).ok_or(ProposalError::Threshold))
        .transpose()?;
    let confidence = confidence
        .map(|v| probability(v).ok_or(ProposalError::MinConfidence))
        .transpose()?;
    if !now.is_finite() {
        return Err(ProposalError::InvalidTime);
    }
    let (old_enabled, old_threshold, old_confidence, old_revision) =
        if let Some(row) = observed.current {
            let invalid = ProposalError::InvalidCurrent;
            let en = row
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or(ProposalError::InvalidCurrent)?;
            let th = row
                .get("threshold")
                .and_then(probability)
                .ok_or(ProposalError::InvalidCurrent)?;
            let conf = row
                .get("min_confidence")
                .and_then(probability)
                .ok_or(ProposalError::InvalidCurrent)?;
            let revision = row
                .get("revision")
                .and_then(Value::as_i64)
                .filter(|r| *r >= 1)
                .ok_or(ProposalError::InvalidCurrent)?;
            if !row
                .get("updated_at")
                .and_then(Value::as_f64)
                .is_some_and(f64::is_finite)
                || row.get("policy_version").and_then(Value::as_str)
                    != Some(format!("workspace-triage-v1:r{revision}").as_str())
            {
                return Err(invalid);
            }
            (en, th, conf, revision)
        } else {
            (true, 0.75, 0.65, 1)
        };
    Ok(TriageSettingProposal {
        owner_id: owner.user_id().to_owned(),
        prior_revision: observed.current.map(|_| old_revision),
        enabled: enabled.unwrap_or(old_enabled),
        threshold: threshold.unwrap_or(old_threshold),
        min_confidence: confidence.unwrap_or(old_confidence),
        revision: old_revision
            .checked_add(1)
            .ok_or(ProposalError::InvalidCurrent)?,
        updated_at: now,
    })
}

#[allow(dead_code)]
#[path = "workspace_triage_setting_effect.rs"]
pub(crate) mod effect;
