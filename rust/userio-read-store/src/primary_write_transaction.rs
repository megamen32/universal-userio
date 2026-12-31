//! Shared exact primary write admission. Only the fixed existing send-gated
//! operations may use the retained raw principal and transaction effect.
//! No writer opening, activation, listener/route or owner receipt escapes.
use crate::{
    auth_startup_config::SelectedAuthStartup,
    configured_owner_principal::{observe_configured_write_owner, VerifiedConfiguredOwner},
    owner_read_router::{project_capability_status, validate_preference_schema},
    private_stored_token::{
        match_stored_bearer, Scope, StoredGateObservation, VerifiedStoredToken,
    },
    AdmittedOwner, ReadStore,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::Value;
use userio_core::{RestrictionRefusalObservation, StoredHttpStage};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrimaryWriteOperation {
    TriageSet,
    PolicyDefaultSet,
    MessagesPrepare,
}
impl PrimaryWriteOperation {
    pub(crate) fn tool(self) -> &'static str {
        match self {
            Self::TriageSet => "userio.workspace.triage.set",
            Self::PolicyDefaultSet => "userio.workspace.policy.set_default",
            Self::MessagesPrepare => "userio.messages.prepare",
        }
    }
}

#[derive(Debug)]
pub(crate) enum PrimaryWriteError {
    StoredAdmission,
    ConfiguredAdmission,
    SendDisabled,
    PreferenceUnavailable,
    Storage(rusqlite::Error),
}
impl From<rusqlite::Error> for PrimaryWriteError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}
fn admitted_stored_token<'a>(
    db: &'a Connection,
    bearer: &str,
    now: f64,
    operation: PrimaryWriteOperation,
) -> Result<VerifiedStoredToken<'a>, PrimaryWriteError> {
    let token = match_stored_bearer(db, bearer, now)
        .map_err(|_| PrimaryWriteError::StoredAdmission)?
        .ok_or(PrimaryWriteError::StoredAdmission)?;
    check_stored_token(db, &token, now, operation)?;
    Ok(token)
}

fn check_stored_token(
    db: &Connection,
    token: &VerifiedStoredToken<'_>,
    now: f64,
    operation: PrimaryWriteOperation,
) -> Result<(), PrimaryWriteError> {
    use PrimaryWriteError::StoredAdmission;
    use RestrictionRefusalObservation::NoRefusalObserved;
    if !matches!(token.metadata().scope(), Scope::PersonalFull)
        || !matches!(
            token
                .observe_http_refusal(db, now, StoredHttpStage::PostOuter, "/mcp")
                .map_err(|_| StoredAdmission)?,
            StoredGateObservation::Observed(NoRefusalObserved)
        )
        || !matches!(
            token
                .observe_mcp_tail_refusal(db, now, operation.tool())
                .map_err(|_| StoredAdmission)?,
            StoredGateObservation::Observed(NoRefusalObserved)
        )
    {
        return Err(StoredAdmission);
    }
    Ok(())
}

fn checked_send(db: &Connection, owner: &str) -> Result<(), PrimaryWriteError> {
    validate_preference_schema(db).map_err(|_| PrimaryWriteError::PreferenceUnavailable)?;
    let send: Option<String> = db
        .query_row(
            include_str!("owner_send_preference_value.sql"),
            [owner],
            |r| r.get(0),
        )
        .optional()?;
    if !project_capability_status(send.as_deref()) {
        return Err(PrimaryWriteError::SendDisabled);
    }
    Ok(())
}

pub(crate) fn execute_stored_write<E>(
    connection: &mut Connection,
    bearer: &str,
    read_outer: &VerifiedStoredToken<'_>,
    read_inner: &VerifiedStoredToken<'_>,
    operation: PrimaryWriteOperation,
    mut clock: impl FnMut() -> f64,
    effect: impl FnOnce(&Transaction<'_>, &AdmittedOwner<'_>, f64) -> Result<Value, E>,
) -> Result<Value, E>
where
    E: From<PrimaryWriteError> + From<rusqlite::Error>,
{
    use PrimaryWriteError::*;
    if read_outer.metadata() != read_inner.metadata()
        || !read_outer.matches_presented_bearer(bearer)
        || !read_inner.matches_presented_bearer(bearer)
    {
        return Err(StoredAdmission.into());
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let started = clock();
    let result = {
        let outer = admitted_stored_token(&tx, bearer, started, operation)?;
        let inner = admitted_stored_token(&tx, bearer, started, operation)?;
        if outer.metadata() != inner.metadata() || outer.metadata() != read_outer.metadata() {
            return Err(StoredAdmission.into());
        }
        let owner =
            AdmittedOwner::from_admission(inner.metadata().owner_id()).ok_or(StoredAdmission)?;
        checked_send(&tx, owner.user_id())?;
        let result = effect(&tx, &owner, started)?;
        let finished = clock();
        if !finished.is_finite() || finished < started {
            return Err(StoredAdmission.into());
        }
        check_stored_token(&tx, &outer, finished, operation)?;
        check_stored_token(&tx, &inner, finished, operation)?;
        checked_send(&tx, owner.user_id())?;
        result
    };
    tx.commit()?;
    Ok(result)
}

pub(crate) fn execute_configured_write<E>(
    connection: &mut Connection,
    policy: &SelectedAuthStartup,
    authorization: &str,
    read_store: &ReadStore,
    read_outer: &VerifiedConfiguredOwner<'_>,
    read_inner: &VerifiedConfiguredOwner<'_>,
    _operation: PrimaryWriteOperation,
    mut clock: impl FnMut() -> f64,
    effect: impl FnOnce(&Transaction<'_>, &AdmittedOwner<'_>, f64) -> Result<Value, E>,
) -> Result<Value, E>
where
    E: From<PrimaryWriteError> + From<rusqlite::Error>,
{
    use PrimaryWriteError::*;
    if !read_outer.matches_presented_authorization(authorization)
        || !read_inner.matches_presented_authorization(authorization)
    {
        return Err(ConfiguredAdmission.into());
    }
    let expected_outer = read_outer
        .current_identity(read_store)
        .map_err(|_| ConfiguredAdmission)?;
    let expected_inner = read_inner
        .current_identity(read_store)
        .map_err(|_| ConfiguredAdmission)?;
    if expected_outer != expected_inner {
        return Err(ConfiguredAdmission.into());
    }
    let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let started = clock();
    let result = {
        let outer = observe_configured_write_owner(&tx, policy, authorization)
            .map_err(|_| ConfiguredAdmission)?;
        let inner = observe_configured_write_owner(&tx, policy, authorization)
            .map_err(|_| ConfiguredAdmission)?;
        if outer != inner || &outer != expected_outer {
            return Err(ConfiguredAdmission.into());
        }
        let owner = AdmittedOwner::from_admission(inner.user_id()).ok_or(ConfiguredAdmission)?;
        checked_send(&tx, owner.user_id())?;
        let result = effect(&tx, &owner, started)?;
        let finished = clock();
        if !finished.is_finite() || finished < started {
            return Err(ConfiguredAdmission.into());
        }
        let rechecked = observe_configured_write_owner(&tx, policy, authorization)
            .map_err(|_| ConfiguredAdmission)?;
        if rechecked != outer || rechecked != inner {
            return Err(ConfiguredAdmission.into());
        }
        checked_send(&tx, owner.user_id())?;
        result
    };
    tx.commit()?;
    Ok(result)
}
