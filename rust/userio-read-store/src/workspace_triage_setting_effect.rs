//! Execute the existing owner-bound MCP workspace.triage.set.
//! The caller supplies already-admitted owner, exact operation admission
//! and its selected writable store. Never issue authority or activate a route.
use super::{propose, ObservedTriage, ProposalError, TRIAGE_SETTINGS_UPSERT};
use crate::{owner_read_router::project_capability_status, AdmittedOwner};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

#[derive(Debug)]
pub(crate) enum TriageEffectError {
    Proposal(ProposalError),
    SendDisabled,
    RecordChanged,
    UnexpectedReadback,
    Projection(super::super::WorkspacePolicyReadError),
    Storage(rusqlite::Error),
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
    use TriageEffectError::*;
    let plan = propose(owner, observed, patch, now)?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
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
    tx.commit()?;
    Ok(json!({"ok":true,"settings":expected}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!(
            "../fixtures/workspace_triage_setting_effect.sql"
        ))
        .unwrap();
        db
    }
    fn obs(current: Option<&Value>) -> ObservedTriage<'_> {
        ObservedTriage {
            owner_id: "a",
            send_gate: Some(true),
            current,
        }
    }
    #[test]
    fn absence_partial_and_equal_patch_bump() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        let first =
            apply_triage_settings(&mut db, &owner, &obs(None), &json!({"enabled":false}), 10.)
                .unwrap();
        assert_eq!(
            first,
            json!({"ok":true,"settings":{"enabled":false,"threshold":0.75,"min_confidence":0.65,"revision":2,"updated_at":10.,"policy_version":"workspace-triage-v1:r2"}})
        );
        let next = apply_triage_settings(
            &mut db,
            &owner,
            &obs(Some(&first["settings"])),
            &json!({"threshold":0.1}),
            11.,
        )
        .unwrap();
        assert_eq!(next["settings"]["enabled"], false);
        assert_eq!(next["settings"]["revision"], 3);
        let same = apply_triage_settings(
            &mut db,
            &owner,
            &obs(Some(&next["settings"])),
            &json!({"threshold":0.1}),
            12.,
        )
        .unwrap();
        assert_eq!(same["settings"]["revision"], 4);
        assert_eq!(
            db.query_row(
                "SELECT revision FROM workspace_triage_settings WHERE user_id='b'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            9
        );
    }
    #[test]
    fn actual_gate_and_stale_observation_refuse() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        let patch = json!({"enabled":false});
        let first = apply_triage_settings(&mut db, &owner, &obs(None), &patch, 10.).unwrap();
        assert!(matches!(
            apply_triage_settings(&mut db, &owner, &obs(None), &patch, 11.),
            Err(TriageEffectError::RecordChanged)
        ));
        db.execute_batch(
            "UPDATE user_preferences SET value='0' WHERE user_id='a' AND key='capability:send'",
        )
        .unwrap();
        assert!(matches!(
            apply_triage_settings(&mut db, &owner, &obs(Some(&first["settings"])), &patch, 11.),
            Err(TriageEffectError::SendDisabled)
        ));
        assert_eq!(
            db.query_row(
                "SELECT revision FROM workspace_triage_settings WHERE user_id='a'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            2
        );
    }
    #[test]
    fn sabotage_readback_rolls_back() {
        let mut db = fixture();
        let owner = AdmittedOwner::from_admission("a").unwrap();
        db.execute_batch("CREATE TRIGGER sabotage AFTER INSERT ON workspace_triage_settings WHEN NEW.user_id='a' BEGIN UPDATE workspace_triage_settings SET threshold=0.1 WHERE user_id='a'; END").unwrap();
        assert!(matches!(
            apply_triage_settings(&mut db, &owner, &obs(None), &json!({"enabled":false}), 10.),
            Err(TriageEffectError::UnexpectedReadback)
        ));
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM workspace_triage_settings WHERE user_id='a'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }
}
