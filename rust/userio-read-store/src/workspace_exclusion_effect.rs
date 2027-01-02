//! Execute only the already admitted legacy exclusion add/remove operation.
//! Recheck the observed owner, actual send preference, alias, source and
//! revision under a single immediate transaction. No credential, grant,
//! generic policy writer or public route is introduced.
use super::{propose, ObservedExclusion, Operation, ProposalError, Step};
use crate::{owner_read_router::project_capability_status, AdmittedOwner};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

#[derive(Debug)]
pub(crate) enum ExclusionEffectError {
    Proposal(ProposalError),
    Admission(crate::primary_write_transaction::PrimaryWriteError),
    InvalidRequest,
    SendDisabled,
    StaleObservation,
    UnexpectedReadback,
    Storage(rusqlite::Error),
}

impl From<crate::primary_write_transaction::PrimaryWriteError> for ExclusionEffectError {
    fn from(error: crate::primary_write_transaction::PrimaryWriteError) -> Self {
        Self::Admission(error)
    }
}
impl From<rusqlite::Error> for ExclusionEffectError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
impl From<ProposalError> for ExclusionEffectError {
    fn from(error: ProposalError) -> Self {
        Self::Proposal(error)
    }
}

type Metadata = (String, String, f64, f64);
type Revision = (String, f64);

fn metadata(
    tx: &Transaction<'_>,
    sql: &str,
    owner: &str,
    chat: &str,
) -> Result<Option<Metadata>, ExclusionEffectError> {
    let value = tx
        .query_row(sql, params![owner, chat], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?;
    if let Some((_, _, created, updated)) = &value {
        if !f64::is_finite(*created) || !f64::is_finite(*updated) {
            return Err(ExclusionEffectError::UnexpectedReadback);
        }
    }
    Ok(value)
}
fn revision(tx: &Transaction<'_>, owner: &str) -> Result<Option<Revision>, ExclusionEffectError> {
    Ok(tx
        .query_row(
            include_str!("workspace_exclusion_effect_revision.sql"),
            [owner],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}
fn revision_number(value: Option<&Revision>) -> Result<i64, ExclusionEffectError> {
    let Some((raw, updated)) = value else {
        return Ok(0);
    };
    if !updated.is_finite() {
        return Err(ExclusionEffectError::StaleObservation);
    }
    // Readback must agree with the exact legacy SQLite numeric value. Refuse
    // malformed or noncanonical prior revision rather than repair policy.
    let number = raw
        .parse::<i64>()
        .ok()
        .filter(|n| *n >= 0 && n.to_string() == *raw)
        .ok_or(ExclusionEffectError::StaleObservation)?;
    Ok(number)
}
fn alias(
    tx: &Transaction<'_>,
    owner: &str,
    chat: &str,
) -> Result<Option<String>, ExclusionEffectError> {
    Ok(tx
        .query_row(
            include_str!("conversation_delete_local_alias.sql"),
            params![owner, chat],
            |r| r.get(0),
        )
        .optional()?)
}

pub(crate) fn apply_exclusion(
    connection: &mut Connection,
    owner: &AdmittedOwner<'_>,
    observed: &ObservedExclusion<'_>,
    operation: Operation,
    args: &Value,
    now: f64,
    revision_now: f64,
) -> Result<Value, ExclusionEffectError> {
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let result =
        apply_exclusion_in_transaction(&tx, owner, observed, operation, args, now, revision_now)?;
    tx.commit()?;
    Ok(result)
}
fn apply_exclusion_in_transaction(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    observed: &ObservedExclusion<'_>,
    operation: Operation,
    args: &Value,
    now: f64,
    revision_now: f64,
) -> Result<Value, ExclusionEffectError> {
    use ExclusionEffectError::*;
    let plan = propose(owner, observed, operation, args, now, revision_now)?;
    let user = owner.user_id();
    let gate: Option<String> = tx
        .query_row(
            include_str!("owner_send_preference_value.sql"),
            [user],
            |r| r.get(0),
        )
        .optional()?;
    if !project_capability_status(gate.as_deref()) {
        return Err(SendDisabled);
    }
    let canonical =
        alias(tx, user, observed.requested_id)?.unwrap_or_else(|| observed.requested_id.to_owned());
    if canonical != plan.resolved_id {
        return Err(StaleObservation);
    }
    let chat = canonical.as_str();
    if operation == Operation::Add && alias(tx, user, chat)?.is_some() {
        return Err(StaleObservation);
    }
    let conversation: Option<(String, Option<String>)> = tx
        .query_row(
            include_str!("workspace_exclusion_effect_conversation.sql"),
            params![user, chat],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if conversation.as_ref().map(|(s, _)| s.as_str()) != observed.source {
        return Err(StaleObservation);
    }
    let previous_revision = revision(tx, user)?;
    if observed.revision != Some(revision_number(previous_revision.as_ref())?) {
        return Err(StaleObservation);
    }
    let target_sql = include_str!("workspace_exclusion_effect_target.sql");
    let rule_sql = include_str!("workspace_exclusion_effect_rule.sql");
    let prior = metadata(tx, target_sql, user, chat)?;
    let previous_rule = metadata(tx, rule_sql, user, chat)?;
    if observed
        .exclusion_present
        .is_some_and(|present| present != prior.is_some())
    {
        return Err(StaleObservation);
    }
    let bump = |expected: &mut Option<Revision>| -> Result<(), ExclusionEffectError> {
        if plan.steps.contains(&Step::Bump) {
            let next = plan.next_revision.ok_or(StaleObservation)?;
            if tx.execute(Step::Bump.sql(), params![user, revision_now])? != 1 {
                return Err(UnexpectedReadback);
            }
            *expected = Some((next.to_string(), revision_now));
        }
        Ok(())
    };
    let mut expected_revision = previous_revision;
    let result = match operation {
        Operation::Add => {
            let Some((source, chat_name)) = conversation.clone() else {
                return Err(StaleObservation);
            };
            let created = prior.as_ref().map(|r| r.2).unwrap_or(now);
            let rule_created = previous_rule.as_ref().map(|r| r.2).unwrap_or(now);
            if tx.execute(
                Step::RefreshExclusion.sql(),
                params![user, chat, source, plan.reason, now, now],
            )? != 1
                || tx.execute(
                    Step::IgnoreRule.sql(),
                    params![user, chat, plan.reason, now, now],
                )? != 1
            {
                return Err(UnexpectedReadback);
            }
            tx.execute(Step::Retire.sql(), params![user, chat])?;
            bump(&mut expected_revision)?;
            if tx
                .query_row(
                    include_str!("workspace_exclusion_effect_remaining_eligible.sql"),
                    params![user, chat],
                    |_| Ok(()),
                )
                .optional()?
                .is_some()
            {
                return Err(UnexpectedReadback);
            }
            if metadata(tx, target_sql, user, chat)?
                != Some((source.clone(), plan.reason.clone(), created, now))
                || metadata(tx, rule_sql, user, chat)?
                    != Some(("ignore".to_owned(), plan.reason.clone(), rule_created, now))
            {
                return Err(UnexpectedReadback);
            }
            json!({"ok":true,"exclusion":{"conversation_id":chat,"source":source,"chat_name":chat_name,
                "reason":plan.reason,"created_at":created,"updated_at":now}})
        }
        Operation::Remove => {
            let removed = tx.execute(Step::DeleteExclusion.sql(), params![user, chat])?;
            let rule_removed = tx.execute(Step::DeleteIgnoreRule.sql(), params![user, chat])?;
            bump(&mut expected_revision)?;
            let mut expected_rule = previous_rule;
            let ignored = expected_rule.as_ref().is_some_and(|r| r.0 == "ignore");
            if ignored {
                expected_rule = None;
            }
            if removed != prior.is_some() as usize
                || rule_removed != ignored as usize
                || plan.expected_removal != Some(removed == 1)
                || metadata(tx, target_sql, user, chat)?.is_some()
                || metadata(tx, rule_sql, user, chat)? != expected_rule
            {
                return Err(UnexpectedReadback);
            }
            json!({"ok":true,"removed":removed==1})
        }
    };
    let final_conversation: Option<(String, Option<String>)> = tx
        .query_row(
            include_str!("workspace_exclusion_effect_conversation.sql"),
            params![user, chat],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if final_conversation != conversation
        || alias(tx, user, observed.requested_id)?
            .unwrap_or_else(|| observed.requested_id.to_owned())
            != canonical
        || revision(tx, user)? != expected_revision
    {
        return Err(UnexpectedReadback);
    }
    // Keep removal/readback, and all add policy effects in this transaction;
    // a failed confirmation never leaves partly updated workspace policy.
    Ok(result)
}

pub(crate) fn parse_exclusion(
    args: &Value,
    operation: Operation,
) -> Result<&str, ExclusionEffectError> {
    let fields = args
        .as_object()
        .ok_or(ExclusionEffectError::InvalidRequest)?;
    if fields
        .keys()
        .any(|key| key != "conversation_id" && !(operation == Operation::Add && key == "reason"))
    {
        return Err(ExclusionEffectError::InvalidRequest);
    }
    let id = fields
        .get("conversation_id")
        .and_then(Value::as_str)
        .map(|s| {
            s.trim_matches(|c: char| c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c))
        })
        .filter(|s| !s.is_empty() && s.chars().count() <= 128)
        .ok_or(ExclusionEffectError::InvalidRequest)?;
    match fields.get("reason") {
        None | Some(Value::Null) => {}
        Some(Value::String(s))
            if s.trim_matches(|c: char| {
                c.is_whitespace() || ('\u{001c}'..='\u{001f}').contains(&c)
            })
            .chars()
            .count()
                <= 500 => {}
        _ => return Err(ExclusionEffectError::InvalidRequest),
    }
    Ok(id)
}
fn primary_exclusion_effect(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    operation: Operation,
    args: &Value,
    now: f64,
) -> Result<Value, ExclusionEffectError> {
    let request = parse_exclusion(args, operation)?;
    let user = owner.user_id();
    let canonical = alias(tx, user, request)?.unwrap_or_else(|| request.to_owned());
    let terminal = alias(tx, user, &canonical)?.is_none();
    if operation == Operation::Add && !terminal {
        return Err(ExclusionEffectError::StaleObservation);
    }
    let conversation: Option<(String, Option<String>)> = tx
        .query_row(
            include_str!("workspace_exclusion_effect_conversation.sql"),
            params![user, canonical],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let present = metadata(
        tx,
        include_str!("workspace_exclusion_effect_target.sql"),
        user,
        &canonical,
    )?
    .is_some();
    let prior_revision = revision_number(revision(tx, user)?.as_ref())?;
    // The effect only receives facts observed from the exact selected writer
    // transaction after the enclosing shared real send admission.
    let observed = ObservedExclusion {
        owner_id: user,
        send_gate: Some(true),
        requested_id: request,
        resolved_id: &canonical,
        terminal_alias_verified: terminal,
        source: conversation.as_ref().map(|(s, _)| s.as_str()),
        exclusion_present: Some(present),
        revision: Some(prior_revision),
    };
    apply_exclusion_in_transaction(tx, owner, &observed, operation, args, now, now)
}
macro_rules! primary_exclusion {
    ($stored:ident,$configured:ident,$operation:ident,$primary:ident) => {
        pub(crate) fn $stored(
            connection: &mut Connection,
            bearer: &str,
            outer: &crate::private_stored_token::VerifiedStoredToken<'_>,
            inner: &crate::private_stored_token::VerifiedStoredToken<'_>,
            args: &Value,
            clock: impl FnMut() -> f64,
        ) -> Result<Value, ExclusionEffectError> {
            parse_exclusion(args, Operation::$operation)?;
            crate::primary_write_transaction::execute_stored_write(
                connection,
                bearer,
                outer,
                inner,
                crate::primary_write_transaction::PrimaryWriteOperation::$primary,
                clock,
                |tx, owner, now| {
                    primary_exclusion_effect(tx, owner, Operation::$operation, args, now)
                },
            )
        }
        pub(crate) fn $configured(
            connection: &mut Connection,
            policy: &crate::auth_startup_config::SelectedAuthStartup,
            authorization: &str,
            store: &crate::ReadStore,
            outer: &crate::configured_owner_principal::VerifiedConfiguredOwner<'_>,
            inner: &crate::configured_owner_principal::VerifiedConfiguredOwner<'_>,
            args: &Value,
            clock: impl FnMut() -> f64,
        ) -> Result<Value, ExclusionEffectError> {
            parse_exclusion(args, Operation::$operation)?;
            crate::primary_write_transaction::execute_configured_write(
                connection,
                policy,
                authorization,
                store,
                outer,
                inner,
                crate::primary_write_transaction::PrimaryWriteOperation::$primary,
                clock,
                |tx, owner, now| {
                    primary_exclusion_effect(tx, owner, Operation::$operation, args, now)
                },
            )
        }
    };
}
primary_exclusion!(
    apply_primary_stored_exclusion_add,
    apply_primary_configured_exclusion_add,
    Add,
    ExclusionAdd
);
primary_exclusion!(
    apply_primary_stored_exclusion_remove,
    apply_primary_configured_exclusion_remove,
    Remove,
    ExclusionRemove
);

#[cfg(test)]
#[path = "workspace_exclusion_effect_tests.rs"]
mod tests;
