//! Execute the existing owner-bound MCP workspace.triage.set.
//! The caller supplies already-admitted owner, exact operation admission
//! and its selected writable store. Never issue authority or activate a route.
use super::{
    propose, ObservedTriage, ProposalError, TriageSettingProposal, TRIAGE_SETTINGS_UPSERT,
};
use crate::{
    auth_startup_config::SelectedAuthStartup,
    configured_owner_principal::{observe_configured_triage_owner, VerifiedConfiguredOwner},
    owner_read_router::{project_capability_status, validate_preference_schema},
    private_stored_token::{
        match_stored_bearer, Scope, StoredGateObservation, VerifiedStoredToken,
    },
    AdmittedOwner, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};
use userio_core::{RestrictionRefusalObservation, StoredHttpStage};

#[derive(Debug)]
pub(crate) enum TriageEffectError {
    Proposal(ProposalError),
    SendDisabled,
    StoredAdmission,
    ConfiguredAdmission,
    InvalidPatch,
    PreferenceUnavailable,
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

fn admitted_stored_triage_token<'a>(
    db: &'a Connection,
    bearer: &str,
    now: f64,
) -> Result<VerifiedStoredToken<'a>, TriageEffectError> {
    let token = match_stored_bearer(db, bearer, now)
        .map_err(|_| TriageEffectError::StoredAdmission)?
        .ok_or(TriageEffectError::StoredAdmission)?;
    check_stored_triage_token(db, &token, now)?;
    Ok(token)
}

fn check_stored_triage_token(
    db: &Connection,
    token: &VerifiedStoredToken<'_>,
    now: f64,
) -> Result<(), TriageEffectError> {
    use RestrictionRefusalObservation::NoRefusalObserved;
    use TriageEffectError::StoredAdmission;
    if !matches!(token.metadata().scope(), Scope::PersonalFull)
        || !matches!(
            token
                .observe_http_refusal(db, now, StoredHttpStage::PostOuter, "/mcp")
                .map_err(|_| StoredAdmission)?,
            StoredGateObservation::Observed(NoRefusalObserved)
        )
        || !matches!(
            token
                .observe_mcp_tail_refusal(db, now, "userio.workspace.triage.set")
                .map_err(|_| StoredAdmission)?,
            StoredGateObservation::Observed(NoRefusalObserved)
        )
    {
        return Err(StoredAdmission);
    }
    Ok(())
}

fn checked_send(db: &Connection, owner: &str) -> Result<(), TriageEffectError> {
    validate_preference_schema(db).map_err(|_| TriageEffectError::PreferenceUnavailable)?;
    let send: Option<String> = db
        .query_row(
            include_str!("owner_send_preference_value.sql"),
            [owner],
            |r| r.get(0),
        )
        .optional()?;
    if !project_capability_status(send.as_deref()) {
        return Err(TriageEffectError::SendDisabled);
    }
    Ok(())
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

/// Operation-specific effect on an already-owned writable connection. The
/// eventual primary dispatcher must supply the actual framed POST /mcp
/// bearer, both exact matched read-side receipts and its normalized
/// triage.set patch, never a caller-provided owner. The read receipts
/// bind identity but cannot supply writable authority. This does not open or activate that writer. Actual stored full
/// personal admission, capability and readback are all inside this one
/// immediate transaction, with current admission rechecked before commit.
pub(crate) fn apply_primary_stored_triage_request(
    connection: &mut Connection,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    patch: &Value,
    mut clock: impl FnMut() -> f64,
) -> Result<Value, TriageEffectError> {
    use TriageEffectError::*;
    validate_patch(patch)?;
    if read_outer.metadata() != read_inner.metadata()
        || !read_outer.matches_presented_bearer(bearer)
        || !read_inner.matches_presented_bearer(bearer)
    {
        return Err(StoredAdmission);
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let started = clock();
    let result = {
        let outer = admitted_stored_triage_token(&tx, bearer, started)?;
        let inner = admitted_stored_triage_token(&tx, bearer, started)?;
        if outer.metadata() != inner.metadata() || outer.metadata() != read_outer.metadata() {
            return Err(StoredAdmission);
        }
        let owner =
            AdmittedOwner::from_admission(inner.metadata().owner_id()).ok_or(StoredAdmission)?;
        checked_send(&tx, owner.user_id())?;
        let current = super::super::observe_triage_row(&tx, &owner).map_err(Projection)?;
        let observed = ObservedTriage {
            owner_id: owner.user_id(),
            send_gate: Some(true),
            current: current.as_ref(),
        };
        let plan = propose(&owner, &observed, patch, started)?;
        let result = apply_triage_settings_in_transaction(&tx, &owner, &observed, &plan, started)?;
        let finished = clock();
        if !finished.is_finite() || finished < started {
            return Err(StoredAdmission);
        }
        check_stored_triage_token(&tx, &outer, finished)?;
        check_stored_triage_token(&tx, &inner, finished)?;
        checked_send(&tx, owner.user_id())?;
        result
    };
    tx.commit()?;
    Ok(result)
}

/// The configured service is a separate legacy authentication arm. The
/// retained raw configured Authorization must match both real read receipts
/// and the current selected policy. Fresh owner setting, exact owner-role
/// row, operation send permission and write/readback are all obtained on
/// the same held writable transaction. Never open or activate that writer.
pub(crate) fn apply_primary_configured_triage_request(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    patch: &Value,
    mut clock: impl FnMut() -> f64,
) -> Result<Value, TriageEffectError> {
    use TriageEffectError::*;
    validate_patch(patch)?;
    if !read_outer.matches_presented_authorization(authorization)
        || !read_inner.matches_presented_authorization(authorization)
    {
        return Err(ConfiguredAdmission);
    }
    let expected_outer = read_outer
        .current_identity(read_store)
        .map_err(|_| ConfiguredAdmission)?;
    let expected_inner = read_inner
        .current_identity(read_store)
        .map_err(|_| ConfiguredAdmission)?;
    if expected_outer != expected_inner {
        return Err(ConfiguredAdmission);
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let started = clock();
    let result = {
        let outer = observe_configured_triage_owner(&tx, policy, authorization)
            .map_err(|_| ConfiguredAdmission)?;
        let inner = observe_configured_triage_owner(&tx, policy, authorization)
            .map_err(|_| ConfiguredAdmission)?;
        if outer != inner || &outer != expected_outer {
            return Err(ConfiguredAdmission);
        }
        let owner = AdmittedOwner::from_admission(inner.user_id()).ok_or(ConfiguredAdmission)?;
        checked_send(&tx, owner.user_id())?;
        let current = super::super::observe_triage_row(&tx, &owner).map_err(Projection)?;
        let observed = ObservedTriage {
            owner_id: owner.user_id(),
            send_gate: Some(true),
            current: current.as_ref(),
        };
        let plan = propose(&owner, &observed, patch, started)?;
        let result = apply_triage_settings_in_transaction(&tx, &owner, &observed, &plan, started)?;
        let finished = clock();
        if !finished.is_finite() || finished < started {
            return Err(ConfiguredAdmission);
        }
        let rechecked = observe_configured_triage_owner(&tx, policy, authorization)
            .map_err(|_| ConfiguredAdmission)?;
        if rechecked != outer || rechecked != inner {
            return Err(ConfiguredAdmission);
        }
        checked_send(&tx, owner.user_id())?;
        result
    };
    tx.commit()?;
    Ok(result)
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
    fn auth_fixture() -> Connection {
        let db = fixture();
        db.execute_batch("DROP TABLE user_preferences;
            CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
            INSERT INTO user_preferences VALUES('a','capability:send','1',1),('b','capability:send','1',1);
            CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
            CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
            INSERT INTO users VALUES('a','fixture-a','user'),('b','fixture-b','user');").unwrap();
        for (id, bearer, owner, scope, revoked) in [
            ("id-a", "synthetic-a", "a", "full_access", None),
            ("id-b", "synthetic-b", "b", "full_access", None),
            ("id-ro", "synthetic-ro", "a", "read_only", None),
            (
                "id-revoked",
                "synthetic-revoked",
                "a",
                "full_access",
                Some(1.0),
            ),
        ] {
            db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at,revoked_at) VALUES(?1,?2,?3,'personal','access',?4,50,?5)",
                params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope,revoked]).unwrap();
        }
        db
    }
    #[test]
    fn actual_read_pair_and_presented_bearer_cannot_be_remapped_by_writer() {
        let read = auth_fixture();
        let outer = match_stored_bearer(&read, "synthetic-a", 10.)
            .unwrap()
            .unwrap();
        let inner = match_stored_bearer(&read, "synthetic-a", 10.)
            .unwrap()
            .unwrap();
        let other = match_stored_bearer(&read, "synthetic-b", 10.)
            .unwrap()
            .unwrap();
        let patch = json!({"enabled":false});
        let mut writer = auth_fixture();
        assert!(apply_primary_stored_triage_request(
            &mut writer,
            "synthetic-b",
            &outer,
            &inner,
            &patch,
            || 10.
        )
        .is_err());
        assert!(apply_primary_stored_triage_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &other,
            &patch,
            || 10.
        )
        .is_err());
        writer
            .execute_batch("UPDATE api_tokens SET user_id='b' WHERE id='id-a'")
            .unwrap();
        assert!(apply_primary_stored_triage_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &inner,
            &patch,
            || 10.
        )
        .is_err());
        assert_eq!(revision(&writer, "a"), None);
        assert_eq!(revision(&writer, "b"), Some(9));
        writer
            .execute_batch("UPDATE api_tokens SET user_id='a' WHERE id='id-a'")
            .unwrap();
        let reply = apply_primary_stored_triage_request(
            &mut writer,
            "synthetic-a",
            &outer,
            &inner,
            &patch,
            || 10.,
        )
        .unwrap();
        assert_eq!(reply["settings"]["revision"], 2);
        assert_eq!(revision(&writer, "a"), Some(2));
        assert_eq!(revision(&writer, "b"), Some(9));
    }
    fn configured_fixture() -> Connection {
        let db = auth_fixture();
        db.execute_batch(
            "CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
          INSERT INTO settings VALUES('service_owner_user_id','a');
          UPDATE users SET role='owner' WHERE id IN ('a','b');",
        )
        .unwrap();
        db
    }
    #[test]
    fn configured_service_actual_pair_commits_and_refuses_remap() {
        let read_db = configured_fixture();
        read_db.execute_batch("PRAGMA query_only=ON").unwrap();
        let read = crate::ReadStore {
            connection: read_db,
        };
        let policy =
            crate::auth_startup_config::fictional_auth_startup("synthetic-service", "").unwrap();
        let other_policy =
            crate::auth_startup_config::fictional_auth_startup("synthetic-other-service", "")
                .unwrap();
        let raw = "Bearer synthetic-service";
        let outer = read
            .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
            .unwrap();
        let inner = read
            .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
            .unwrap();
        let other = read
            .observe_configured_owner(
                other_policy
                    .match_service("Bearer synthetic-other-service")
                    .unwrap()
                    .unwrap(),
            )
            .unwrap();
        let patch = json!({"enabled":false});
        let mut writer = configured_fixture();
        for (p, header, r) in [
            (&policy, "Bearer wrong", &inner),
            (&other_policy, "Bearer synthetic-other-service", &inner),
            (&policy, raw, &other),
            (&policy, "bearer synthetic-service", &inner),
        ] {
            assert!(apply_primary_configured_triage_request(
                &mut writer,
                p,
                header,
                &read,
                &outer,
                r,
                &patch,
                || 10.
            )
            .is_err());
            assert_eq!(revision(&writer, "a"), None);
            assert_eq!(revision(&writer, "b"), Some(9));
        }
        writer
            .execute_batch("UPDATE settings SET value='b' WHERE key='service_owner_user_id'")
            .unwrap();
        assert!(apply_primary_configured_triage_request(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &patch,
            || 10.
        )
        .is_err());
        assert_eq!(revision(&writer, "a"), None);
        assert_eq!(revision(&writer, "b"), Some(9));
        writer.execute_batch("UPDATE settings SET value='a' WHERE key='service_owner_user_id'; UPDATE users SET role='user' WHERE id='a'").unwrap();
        assert!(apply_primary_configured_triage_request(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &patch,
            || 10.
        )
        .is_err());
        writer
            .execute_batch("UPDATE users SET role='owner' WHERE id='a'")
            .unwrap();
        let reply = apply_primary_configured_triage_request(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &patch,
            || 10.,
        )
        .unwrap();
        assert_eq!(
            reply,
            json!({"ok":true,"settings":{"enabled":false,"threshold":0.75,"min_confidence":0.65,"revision":2,"updated_at":10.,"policy_version":"workspace-triage-v1:r2"}})
        );
        assert_eq!(revision(&writer, "a"), Some(2));
        assert_eq!(revision(&writer, "b"), Some(9));
    }
    #[test]
    fn configured_service_gate_and_owner_remap_during_write_roll_back() {
        let read_db = configured_fixture();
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
        let patch = json!({"enabled":false});
        let mut writer = configured_fixture();
        writer
            .execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='a'")
            .unwrap();
        assert!(matches!(
            apply_primary_configured_triage_request(
                &mut writer,
                &policy,
                raw,
                &read,
                &outer,
                &inner,
                &patch,
                || 10.
            ),
            Err(TriageEffectError::SendDisabled)
        ));
        assert_eq!(revision(&writer, "a"), None);
        writer.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='a'; CREATE TRIGGER remap_on_write AFTER INSERT ON workspace_triage_settings WHEN NEW.user_id='a' BEGIN UPDATE settings SET value='b' WHERE key='service_owner_user_id'; END").unwrap();
        assert!(apply_primary_configured_triage_request(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &patch,
            || 10.
        )
        .is_err());
        assert_eq!(revision(&writer, "a"), None);
        assert_eq!(revision(&writer, "b"), Some(9));
        let owner: String = writer
            .query_row(
                "SELECT value FROM settings WHERE key='service_owner_user_id'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(owner, "a");
    }
    fn revision(db: &Connection, user: &str) -> Option<i64> {
        db.query_row(
            "SELECT revision FROM workspace_triage_settings WHERE user_id=?1",
            [user],
            |r| r.get(0),
        )
        .optional()
        .unwrap()
    }
    fn dispatch_fixture(
        db: &mut Connection,
        bearer: &str,
        patch: &Value,
        clock: impl FnMut() -> f64,
    ) -> Result<Value, TriageEffectError> {
        let read = auth_fixture();
        let outer = match_stored_bearer(&read, bearer, 10.)
            .map_err(|_| TriageEffectError::StoredAdmission)?
            .ok_or(TriageEffectError::StoredAdmission)?;
        let inner = match_stored_bearer(&read, bearer, 10.)
            .map_err(|_| TriageEffectError::StoredAdmission)?
            .ok_or(TriageEffectError::StoredAdmission)?;
        apply_primary_stored_triage_request(db, bearer, &outer, &inner, patch, clock)
    }
    #[test]
    fn stored_bearer_dispatch_commits_only_its_actual_owner() {
        let mut db = auth_fixture();
        let reply =
            dispatch_fixture(&mut db, "synthetic-a", &json!({"enabled":false}), || 10.).unwrap();
        assert_eq!(
            reply,
            json!({"ok":true,"settings":{"enabled":false,"threshold":0.75,"min_confidence":0.65,"revision":2,"updated_at":10.,"policy_version":"workspace-triage-v1:r2"}})
        );
        assert_eq!(revision(&db, "a"), Some(2));
        assert_eq!(revision(&db, "b"), Some(9));
        let reply = dispatch_fixture(
            &mut db,
            "synthetic-b",
            &json!({"min_confidence":0.7}),
            || 11.,
        )
        .unwrap();
        assert_eq!(reply["settings"]["revision"], 10);
        assert_eq!(reply["settings"]["threshold"], 0.2);
        assert_eq!(revision(&db, "a"), Some(2));
        assert_eq!(revision(&db, "b"), Some(10));
    }
    #[test]
    fn stored_bearer_dispatch_refusals_do_not_mutate() {
        let mut db = auth_fixture();
        for (bearer, patch, now) in [
            ("wrong", json!({"enabled":false}), 10.),
            ("id-a", json!({"enabled":false}), 10.),
            ("synthetic-ro", json!({"enabled":false}), 10.),
            ("synthetic-revoked", json!({"enabled":false}), 10.),
            ("synthetic-a", json!({"enabled":false}), 50.),
            ("synthetic-a", json!({"enabled":false,"owner_id":"b"}), 10.),
            ("synthetic-a", json!({"threshold":2.}), 10.),
        ] {
            assert!(dispatch_fixture(&mut db, bearer, &patch, || now).is_err());
            assert_eq!(revision(&db, "a"), None);
            assert_eq!(revision(&db, "b"), Some(9));
        }
        db.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='a'")
            .unwrap();
        assert!(matches!(
            dispatch_fixture(&mut db, "synthetic-a", &json!({"enabled":false}), || 10.),
            Err(TriageEffectError::SendDisabled)
        ));
        assert_eq!(revision(&db, "a"), None);
    }
    #[test]
    fn stored_bearer_dispatch_expiry_and_in_transaction_revoke_roll_back() {
        let mut db = auth_fixture();
        let mut times = [10., 50.].into_iter();
        assert!(
            dispatch_fixture(&mut db, "synthetic-a", &json!({"enabled":false}), || times
                .next()
                .unwrap())
            .is_err()
        );
        assert_eq!(revision(&db, "a"), None);
        db.execute_batch("CREATE TRIGGER revoke_on_write AFTER INSERT ON workspace_triage_settings WHEN NEW.user_id='a' BEGIN UPDATE api_tokens SET revoked_at=10 WHERE id='id-a'; END").unwrap();
        assert!(
            dispatch_fixture(&mut db, "synthetic-a", &json!({"enabled":false}), || 10.).is_err()
        );
        assert_eq!(revision(&db, "a"), None);
        let revoked: Option<f64> = db
            .query_row(
                "SELECT revoked_at FROM api_tokens WHERE id='id-a'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(revoked, None);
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
