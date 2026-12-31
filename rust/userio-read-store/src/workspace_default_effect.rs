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
mod tests {
    use super::*;
    fn fixture() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../fixtures/workspace_default_effect.sql"))
            .unwrap();
        db
    }
    fn auth_fixture() -> Connection {
        let db = fixture();
        db.execute_batch("DROP TABLE user_preferences;
          CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
          INSERT INTO user_preferences VALUES('a','capability:send','1',1),('b','capability:send','1',1);
          CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
          INSERT INTO settings VALUES('service_owner_user_id','a');
          CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
          INSERT INTO users VALUES('a','fixture-a','owner'),('b','fixture-b','owner');
          CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);").unwrap();
        for (id, bearer, owner, scope) in [
            ("id-a", "synthetic-a", "a", "full_access"),
            ("id-ro", "synthetic-ro", "a", "read_only"),
            ("id-b", "synthetic-b", "b", "full_access"),
        ] {
            db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,?2,?3,'personal','access',?4,50)",
                params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
        }
        db
    }
    #[test]
    fn exact_primary_telegram_bot_setting_mutates_only_bot_default_and_owned_events() {
        let read = auth_fixture();
        let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-a", 10.)
            .unwrap()
            .unwrap();
        let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-a", 10.)
            .unwrap()
            .unwrap();
        let readonly = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
            .unwrap()
            .unwrap();
        let mut writer = auth_fixture();
        let args = json!({"enabled":false});
        assert!(apply_primary_stored_telegram_bots_request(
            &mut writer,
            "synthetic-ro",
            &readonly,
            &readonly,
            &args,
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_telegram_bots_request(
            &mut writer,
            "synthetic-b",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_telegram_bots_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &inner,
            &json!({"enabled":false,"conversation_kind":"direct"}),
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_telegram_bots_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &inner,
            &json!({"enabled":null}),
            || 10.
        )
        .is_err());
        writer
            .execute_batch(
                "UPDATE user_preferences SET value='0' WHERE user_id='a' AND key='capability:send'",
            )
            .unwrap();
        assert!(apply_primary_stored_telegram_bots_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        writer
            .execute_batch(
                "UPDATE user_preferences SET value='1' WHERE user_id='a' AND key='capability:send'",
            )
            .unwrap();
        let result = apply_primary_stored_telegram_bots_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &inner,
            &args,
            || 10.,
        )
        .unwrap();
        assert_eq!(result["defaults"]["telegram_bot"], false);
        assert_eq!(result["defaults"]["direct"], true);
        assert_eq!(result["revision"], 1);
        assert_eq!(eligible(&writer, "a", "5"), 0);
        assert_eq!(eligible(&writer, "a", "2"), 1);
        assert_eq!(eligible(&writer, "b", "5"), 1);
        let result = apply_primary_stored_telegram_bots_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &inner,
            &json!({"enabled":"TRUE"}),
            || 11.,
        )
        .unwrap();
        assert_eq!(result["defaults"]["telegram_bot"], true);
        assert_eq!(result["revision"], 2);
        assert_eq!(eligible(&writer, "a", "5"), 0);
        writer.execute_batch("CREATE TRIGGER sabotage AFTER UPDATE ON workspace_policy_defaults WHEN NEW.user_id='a' AND NEW.conversation_kind='telegram_bot' BEGIN UPDATE workspace_policy_defaults SET enabled=1 WHERE user_id=NEW.user_id AND conversation_kind=NEW.conversation_kind; END;").unwrap();
        assert!(apply_primary_stored_telegram_bots_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &inner,
            &args,
            || 12.
        )
        .is_err());
        assert_eq!(writer.query_row("SELECT enabled FROM workspace_policy_defaults WHERE user_id='a' AND conversation_kind='telegram_bot'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert_eq!(writer.query_row("SELECT value FROM user_preferences WHERE user_id='a' AND key='workspace_policy_revision'",[],|r|r.get::<_,String>(0)).unwrap(),"2");
    }
    #[test]
    fn actual_primary_policy_default_commits_real_retirement_only_for_admitted_owner() {
        let read = auth_fixture();
        let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-a", 10.)
            .unwrap()
            .unwrap();
        let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-a", 10.)
            .unwrap()
            .unwrap();
        let readonly = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
            .unwrap()
            .unwrap();
        let args = json!({"conversation_kind":"direct","enabled":false});
        let mut writer = auth_fixture();
        assert!(apply_primary_stored_default_request(
            &mut writer,
            "synthetic-ro",
            &readonly,
            &readonly,
            &args,
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_default_request(
            &mut writer,
            "synthetic-b",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_default_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &inner,
            &json!({"conversation_kind":"direct","enabled":false,"owner_id":"b"}),
            || 10.
        )
        .is_err());
        assert_eq!(eligible(&writer, "a", "1"), 1);
        writer
            .execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='a'")
            .unwrap();
        assert!(apply_primary_stored_default_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        writer
            .execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='a'")
            .unwrap();
        let mut times = [10., 50.].into_iter();
        assert!(apply_primary_stored_default_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &inner,
            &args,
            || times.next().unwrap()
        )
        .is_err());
        assert_eq!(eligible(&writer, "a", "1"), 1);
        let result = apply_primary_stored_default_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &inner,
            &args,
            || 10.,
        )
        .unwrap();
        assert_eq!(
            result,
            json!({"ok":true,"defaults":{"direct":false,"group":false,"channel":false,"unknown":false,"telegram_bot":false},"revision":1})
        );
        for (msg, want) in [("1", 0), ("2", 1), ("3", 0), ("4", 0), ("5", 1)] {
            assert_eq!(eligible(&writer, "a", msg), want);
        }
        assert_eq!(eligible(&writer, "b", "5"), 1);
    }
    #[test]
    fn actual_configured_policy_default_refuses_trigger_remap_and_then_commits() {
        let read_db = auth_fixture();
        read_db.execute_batch("PRAGMA query_only=ON").unwrap();
        let read = crate::ReadStore {
            connection: read_db,
        };
        let policy =
            crate::auth_startup_config::fictional_auth_startup("synthetic-service", "").unwrap();
        let raw = "Bearer synthetic-service";
        let outer = read
            .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
            .unwrap();
        let inner = read
            .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
            .unwrap();
        let args = json!({"conversation_kind":"direct","enabled":false});
        let mut writer = auth_fixture();
        writer.execute_batch("CREATE TRIGGER remap_on_default AFTER UPDATE ON workspace_policy_defaults WHEN NEW.user_id='a' BEGIN UPDATE settings SET value='b'; END").unwrap();
        assert!(apply_primary_configured_default_request(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &args,
            || 10.
        )
        .is_err());
        assert_eq!(eligible(&writer, "a", "1"), 1);
        assert_eq!(eligible(&writer, "b", "5"), 1);
        writer
            .execute_batch("DROP TRIGGER remap_on_default")
            .unwrap();
        let result = apply_primary_configured_default_request(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &args,
            || 10.,
        )
        .unwrap();
        assert_eq!(result["revision"], 1);
        assert_eq!(eligible(&writer, "a", "1"), 0);
        assert_eq!(eligible(&writer, "b", "5"), 1);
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
