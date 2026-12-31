//! Execute the existing admitted MCP workspace.policy.set_default mutation.
//! Already-verified owner/send operation and selected writable store must
//! come from the real caller. No production admission or active route.
use super::{propose, ObservedDefault, ProposalError, RequestedStep};
use crate::{owner_read_router::project_capability_status, AdmittedOwner};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

#[derive(Debug)]
pub(crate) enum DefaultEffectError {
    Proposal(ProposalError),
    SendDisabled,
    RevisionChanged,
    UnexpectedReadback,
    Projection(super::super::WorkspacePolicyReadError),
    Storage(rusqlite::Error),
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
    use DefaultEffectError::*;
    let plan = propose(owner, observed, args, now, revision_now)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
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
    tx.commit()?;
    Ok(json!({"ok":true,"defaults":after["defaults"],"revision":after["revision"]}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../fixtures/workspace_default_effect.sql"))
            .unwrap();
        db
    }
    fn obs(revision: i64) -> ObservedDefault<'static> {
        ObservedDefault {
            owner_id: "a",
            send_gate: Some(true),
            revision: Some(revision),
        }
    }
    fn eligible(db: &Connection, owner: &str, msg: &str) -> i64 {
        db.query_row(
            "SELECT eligible FROM workspace_events WHERE user_id=?1 AND message_id=?2",
            params![owner, msg],
            |r| r.get(0),
        )
        .unwrap()
    }
    #[test]
    fn exact_denial_and_explicit_allow_are_preserved() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        let result = apply_default(
            &mut db,
            &owner,
            &obs(0),
            &json!({"conversation_kind":"direct","enabled":false}),
            10.,
            10.,
        )
        .unwrap();
        assert_eq!(
            result,
            json!({"ok":true,"defaults":{"direct":false,"group":false,"channel":false,"unknown":false,"telegram_bot":false},"revision":1})
        );
        for (msg, want) in [("1", 0), ("2", 1), ("3", 0), ("4", 0), ("5", 1)] {
            assert_eq!(eligible(&db, "a", msg), want);
        }
        assert_eq!(eligible(&db, "b", "5"), 1);
        apply_default(
            &mut db,
            &owner,
            &obs(1),
            &json!({"conversation_kind":"direct","enabled":true}),
            11.,
            11.,
        )
        .unwrap();
        assert_eq!(eligible(&db, "a", "1"), 0);
    }
    #[test]
    fn sender_bot_veto_is_account_owner_scoped() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        apply_default(
            &mut db,
            &owner,
            &obs(0),
            &json!({"conversation_kind":"telegram_bot","enabled":false}),
            10.,
            10.,
        )
        .unwrap();
        assert_eq!(eligible(&db, "a", "5"), 0);
        assert_eq!(eligible(&db, "b", "5"), 1);
        assert_eq!(eligible(&db, "a", "2"), 1);
    }
    #[test]
    fn stale_send_and_ignored_update_refuse_without_commit() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        let args = json!({"conversation_kind":"direct","enabled":false});
        assert!(matches!(
            apply_default(&mut db, &owner, &obs(9), &args, 10., 10.),
            Err(DefaultEffectError::RevisionChanged)
        ));
        db.execute_batch(
            "UPDATE user_preferences SET value='0' WHERE user_id='a' AND key='capability:send'",
        )
        .unwrap();
        assert!(matches!(
            apply_default(&mut db, &owner, &obs(0), &args, 10., 10.),
            Err(DefaultEffectError::SendDisabled)
        ));
        db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='a' AND key='capability:send'; CREATE TRIGGER sabotage BEFORE UPDATE ON workspace_events BEGIN SELECT RAISE(IGNORE); END").unwrap();
        assert!(matches!(
            apply_default(&mut db, &owner, &obs(0), &args, 10., 10.),
            Err(DefaultEffectError::UnexpectedReadback)
        ));
        assert_eq!(eligible(&db, "a", "1"), 1);
        assert_eq!(db.query_row("SELECT enabled FROM workspace_policy_defaults WHERE user_id='a' AND conversation_kind='direct'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }
}
