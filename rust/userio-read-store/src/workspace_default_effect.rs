//! Execute the existing admitted MCP workspace.policy.set_default mutation.
//! Already-verified owner/send operation and selected writable store must
//! come from the real caller. No production admission or active route.
use super::{propose, DefaultSettingProposal, ObservedDefault, ProposalError, RequestedStep};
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
pub(crate) enum DefaultEffectError {
    Proposal(ProposalError),
    SendDisabled,
    Admission(PrimaryWriteError),
    InvalidPatch,
    RevisionChanged,
    UnexpectedReadback,
    Projection(super::super::WorkspacePolicyReadError),
    Storage(rusqlite::Error),
}

impl From<PrimaryWriteError> for DefaultEffectError {
    fn from(error: PrimaryWriteError) -> Self {
        match error {
            PrimaryWriteError::SendDisabled => Self::SendDisabled,
            other => Self::Admission(other),
        }
    }
}
impl From<rusqlite::Error> for DefaultEffectError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<ProposalError> for DefaultEffectError {
    fn from(error: ProposalError) -> Self {
        Self::Proposal(error)
    }
}

/// Persist the category default, retire only legacy effective-denied events,
/// apply bot-sender veto when disabled, bump exact prior revision, then verify
/// all operation readbacks and assemble the real existing response in the
/// owning transaction. Return success only after successful commit.
pub(crate) fn apply_default(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    observed: &ObservedDefault<'_>,
    args: &Value,
    now: f64,
    revision_now: f64,
) -> Result<Value, DefaultEffectError> {
    let plan = propose(owner, observed, args, now, revision_now)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result = apply_default_in_transaction(&tx, owner, &plan, now, revision_now)?;
    tx.commit()?;
    Ok(result)
}

fn apply_default_in_transaction(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    plan: &DefaultSettingProposal,
    now: f64,
    revision_now: f64,
) -> Result<Value, DefaultEffectError> {
    use DefaultEffectError::*;
    let user = owner.user_id();
    let kind = plan.conversation_kind.as_str();
    let enabled = plan.enabled as i64;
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
    let previous: Option<(String, f64)> = tx
        .query_row(
            include_str!("workspace_exclusion_effect_revision.sql"),
            [user],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let revision = match previous {
        None => 0,
        Some((raw, at)) if at.is_finite() => raw
            .parse::<i64>()
            .ok()
            .filter(|n| *n >= 0 && n.to_string() == raw)
            .ok_or(RevisionChanged)?,
        _ => return Err(RevisionChanged),
    };
    if revision != plan.prior_revision {
        return Err(RevisionChanged);
    }
    let before = super::super::project_defaults(&tx, owner).map_err(Projection)?;
    if before["revision"].as_i64() != Some(revision) {
        return Err(RevisionChanged);
    }
    if tx.execute(
        RequestedStep::Upsert.sql(),
        params![user, kind, enabled, now],
    )? != 1
    {
        return Err(UnexpectedReadback);
    }
    tx.execute(
        RequestedStep::RetireDenied.sql(),
        params![user, user, kind, enabled],
    )?;
    if plan.steps.contains(&RequestedStep::RetireBot) {
        tx.execute(RequestedStep::RetireBot.sql(), [user])?;
    }
    if tx.execute(
        RequestedStep::BumpRevision.sql(),
        params![user, revision_now],
    )? != 1
    {
        return Err(UnexpectedReadback);
    }
    let selected: Option<(i64, f64)> = tx
        .query_row(
            include_str!("workspace_default_effect_selected.sql"),
            params![user, kind],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let final_revision: Option<(String, f64)> = tx
        .query_row(
            include_str!("workspace_exclusion_effect_revision.sql"),
            [user],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if selected != Some((enabled, now))
        || final_revision != Some((plan.next_revision.to_string(), revision_now))
    {
        return Err(UnexpectedReadback);
    }
    if tx
        .query_row(
            include_str!("workspace_default_effect_denied_remaining.sql"),
            params![user, user, kind, enabled],
            |_| Ok(()),
        )
        .optional()?
        .is_some()
    {
        return Err(UnexpectedReadback);
    }
    if plan.steps.contains(&RequestedStep::RetireBot)
        && tx
            .query_row(
                include_str!("workspace_default_effect_bot_remaining.sql"),
                [user],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
    {
        return Err(UnexpectedReadback);
    }
    let mut expected = before;
    expected["defaults"][kind] = Value::Bool(plan.enabled);
    expected["revision"] = Value::from(plan.next_revision);
    let after = super::super::project_defaults(&tx, owner).map_err(Projection)?;
    if after != expected {
        return Err(UnexpectedReadback);
    }
    Ok(json!({"ok":true,"defaults":after["defaults"],"revision":after["revision"]}))
}

fn validate_default_args(args: &Value) -> Result<(), DefaultEffectError> {
    if !args.as_object().is_some_and(|fields| {
        fields.len() == 2
            && fields.contains_key("conversation_kind")
            && fields.contains_key("enabled")
    }) {
        return Err(DefaultEffectError::InvalidPatch);
    }
    Ok(())
}

fn apply_admitted_default(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    args: &Value,
    now: f64,
) -> Result<Value, DefaultEffectError> {
    let current =
        super::super::project_defaults(tx, owner).map_err(DefaultEffectError::Projection)?;
    let observed = ObservedDefault {
        owner_id: owner.user_id(),
        send_gate: Some(true),
        revision: current["revision"].as_i64(),
    };
    let plan = propose(owner, &observed, args, now, now)?;
    apply_default_in_transaction(tx, owner, &plan, now, now)
}

/// Primary exact operation on the previously owned writer. Real stored
/// full bearer and two read receipts bind the same owner before mutation.
pub(crate) fn apply_primary_stored_default_request(
    connection: &mut Connection,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, DefaultEffectError> {
    validate_default_args(args)?;
    execute_stored_write(
        connection,
        bearer,
        read_outer,
        read_inner,
        PrimaryWriteOperation::PolicyDefaultSet,
        clock,
        |tx, owner, now| apply_admitted_default(tx, owner, args, now),
    )
}

/// Separate configured-service admission with actual selected config.
pub(crate) fn apply_primary_configured_default_request(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, DefaultEffectError> {
    validate_default_args(args)?;
    execute_configured_write(
        connection,
        policy,
        authorization,
        read_store,
        read_outer,
        read_inner,
        PrimaryWriteOperation::PolicyDefaultSet,
        clock,
        |tx, owner, now| apply_admitted_default(tx, owner, args, now),
    )
}

/// The legacy named Telegram bot tool accepts exactly enabled, and maps
/// to the same actual policy transaction as set_default(telegram_bot).
/// Authorize the named operation itself, not another tool's permission.
pub(crate) fn normalize_telegram_bots(args: &Value) -> Result<Value, DefaultEffectError> {
    let fields = args.as_object().ok_or(DefaultEffectError::InvalidPatch)?;
    if fields.len() != 1 {
        return Err(DefaultEffectError::InvalidPatch);
    }
    let enabled = match fields.get("enabled") {
        Some(Value::Bool(v)) => *v,
        Some(Value::String(s)) if s.eq_ignore_ascii_case("true") => true,
        Some(Value::String(s)) if s.eq_ignore_ascii_case("false") => false,
        _ => return Err(DefaultEffectError::InvalidPatch),
    };
    Ok(json!({"conversation_kind":"telegram_bot","enabled":enabled}))
}
pub(crate) fn apply_primary_stored_telegram_bots_request(
    connection: &mut Connection,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, DefaultEffectError> {
    let patch = normalize_telegram_bots(args)?;
    execute_stored_write(
        connection,
        bearer,
        read_outer,
        read_inner,
        PrimaryWriteOperation::TelegramBotsSet,
        clock,
        |tx, owner, now| apply_admitted_default(tx, owner, &patch, now),
    )
}
pub(crate) fn apply_primary_configured_telegram_bots_request(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    args: &Value,
    clock: impl FnMut() -> f64,
) -> Result<Value, DefaultEffectError> {
    let patch = normalize_telegram_bots(args)?;
    execute_configured_write(
        connection,
        policy,
        authorization,
        read_store,
        read_outer,
        read_inner,
        PrimaryWriteOperation::TelegramBotsSet,
        clock,
        |tx, owner, now| apply_admitted_default(tx, owner, &patch, now),
    )
}

#[cfg(test)]
#[path = "workspace_default_effect_tests.rs"]
mod tests;
