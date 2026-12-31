//! Execute the existing owner-bound MCP workspace.triage.set.
//! The caller supplies already-admitted owner, exact operation admission
//! and its selected writable store. Never issue authority or activate a route.
use super::{
    propose, ObservedTriage, ProposalError, TriageSettingProposal, TRIAGE_SETTINGS_UPSERT,
};
#[cfg(test)]
use crate::private_stored_token::match_stored_bearer;
use crate::{
    auth_startup_config::SelectedAuthStartup,
    configured_owner_principal::VerifiedConfiguredOwner,
    owner_read_router::project_capability_status,
    primary_write_transaction::{
        execute_configured_write, execute_stored_write, PrimaryWriteError, PrimaryWriteOperation,
    },
    private_stored_token::VerifiedStoredToken,
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

#[derive(Debug)]
pub(crate) enum TriageEffectError {
    Proposal(ProposalError),
    SendDisabled,
    StoredAdmission,
    ConfiguredAdmission,
    InvalidPatch,
    PreferenceUnavailable,
    Lifecycle(crate::draft_expiry_effect::DraftExpiryError),
    RecordChanged,
    UnexpectedReadback,
    Projection(super::super::WorkspacePolicyReadError),
    Storage(rusqlite::Error),
}

impl From<PrimaryWriteError> for TriageEffectError {
    fn from(error: PrimaryWriteError) -> Self {
        match error {
            PrimaryWriteError::StoredAdmission => Self::StoredAdmission,
            PrimaryWriteError::ConfiguredAdmission => Self::ConfiguredAdmission,
            PrimaryWriteError::SendDisabled => Self::SendDisabled,
            PrimaryWriteError::PreferenceUnavailable | PrimaryWriteError::ReadDisabled => {
                Self::PreferenceUnavailable
            }
            PrimaryWriteError::DraftExpiry(error) => Self::Lifecycle(error),
            PrimaryWriteError::Storage(error) => Self::Storage(error),
        }
    }
}
impl From<rusqlite::Error> for TriageEffectError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<ProposalError> for TriageEffectError {
    fn from(error: ProposalError) -> Self {
        Self::Proposal(error)
    }
}

/// The legacy three-field upsert and revision, with current actual DB send
/// gate and exact same-owner observation rechecked. The absence of a stored
/// row is distinct from its projected defaults. Preserve untouched fields
/// and bump even for equal patches. Validate complete projected and raw
/// readback before commit, return the existing API result only after commit.
pub(crate) fn apply_triage_settings(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    observed: &ObservedTriage<'_>,
    patch: &Value,
    now: f64,
) -> Result<Value, TriageEffectError> {
    let plan = propose(owner, observed, patch, now)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = apply_triage_settings_in_transaction(&tx, owner, observed, &plan, now)?;
    tx.commit()?;
    Ok(result)
}

fn apply_triage_settings_in_transaction(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    observed: &ObservedTriage<'_>,
    plan: &TriageSettingProposal,
    now: f64,
) -> Result<Value, TriageEffectError> {
    use TriageEffectError::*;
    let user = owner.user_id();
    let send: Option<String> = tx
        .query_row(
            include_str!("owner_send_preference_value.sql"),
            [user],
            |r| r.get(0),
        )
        .optional()?;
    if !project_capability_status(send.as_deref()) {
        return Err(SendDisabled);
    }
    let before = super::super::observe_triage_row(&tx, owner).map_err(Projection)?;
    if before.as_ref() != observed.current {
        return Err(RecordChanged);
    }
    let enabled = plan.enabled as i64;
    if tx.execute(
        TRIAGE_SETTINGS_UPSERT,
        params![
            user,
            enabled,
            plan.threshold,
            plan.min_confidence,
            plan.revision,
            now
        ],
    )? != 1
    {
        return Err(UnexpectedReadback);
    }
    let raw: Option<(String, i64, f64, f64, i64, f64)> = {
        let mut stmt = tx.prepare(include_str!("workspace_triage_setting_effect_exact.sql"))?;
        let mut rows = stmt.query([user])?;
        let row = rows
            .next()?
            .map(|r| {
                Ok::<_, rusqlite::Error>((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })
            .transpose()?;
        if rows.next()?.is_some() {
            return Err(UnexpectedReadback);
        }
        row
    };
    if raw
        != Some((
            user.to_owned(),
            enabled,
            plan.threshold,
            plan.min_confidence,
            plan.revision,
            now,
        ))
    {
        return Err(UnexpectedReadback);
    }
    let expected = json!({"enabled":plan.enabled,"threshold":plan.threshold,"min_confidence":plan.min_confidence,
        "revision":plan.revision,"updated_at":now,"policy_version":format!("workspace-triage-v1:r{}",plan.revision)});
    let after = super::super::observe_triage_row(&tx, owner).map_err(Projection)?;
    if after.as_ref() != Some(&expected) {
        return Err(UnexpectedReadback);
    }
    Ok(json!({"ok":true,"settings":expected}))
}

fn validate_patch(patch: &Value) -> Result<(), TriageEffectError> {
    if !patch.as_object().is_some_and(|fields| {
        fields
            .keys()
            .all(|key| matches!(key.as_str(), "enabled" | "threshold" | "min_confidence"))
    }) {
        return Err(TriageEffectError::InvalidPatch);
    }
    Ok(())
}

/// Actual stored bearer, same immediate writer transaction and existing
/// effect. Read receipts bind identity only; no writer opens here.
pub(crate) fn apply_primary_stored_triage_request(
    connection: &mut Connection,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    patch: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, TriageEffectError> {
    validate_patch(patch)?;
    execute_stored_write(
        connection,
        bearer,
        read_outer,
        read_inner,
        PrimaryWriteOperation::TriageSet,
        clock,
        |tx, owner, started| apply_admitted_triage(tx, owner, patch, started),
    )
}

/// The exact distinct configured-service admission arm.
pub(crate) fn apply_primary_configured_triage_request(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    patch: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, TriageEffectError> {
    validate_patch(patch)?;
    execute_configured_write(
        connection,
        policy,
        authorization,
        read_store,
        read_outer,
        read_inner,
        PrimaryWriteOperation::TriageSet,
        clock,
        |tx, owner, started| apply_admitted_triage(tx, owner, patch, started),
    )
}

fn apply_admitted_triage(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    patch: &Value,
    started: f64,
) -> Result<Value, TriageEffectError> {
    let current =
        super::super::observe_triage_row(tx, owner).map_err(TriageEffectError::Projection)?;
    let observed = ObservedTriage {
        owner_id: owner.user_id(),
        send_gate: Some(true),
        current: current.as_ref(),
    };
    let plan = propose(owner, &observed, patch, started)?;
    apply_triage_settings_in_transaction(tx, owner, &observed, &plan, started)
}

#[cfg(test)]
#[path = "workspace_triage_setting_effect_tests.rs"]
mod tests;
