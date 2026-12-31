//! Existing connection-principal self display from a real matched stored
//! bearer receipt. This is not an admitted HTTP request, management grant,
//! or configured-service identity. The actual transport still owns inbound,
//! outer/inner credential resolution and canonical request binding.
use super::*;
use crate::{
    owner_capability_preferences::validate_preference_schema,
    owner_send_preference::project_capability_status,
};
use rusqlite::OptionalExtension;
use serde_json::{json, Value};

#[derive(Debug, PartialEq)]
pub(crate) enum SelfDisplay {
    Metadata(Value),
    Refused(&'static str),
    Unavailable,
}

impl VerifiedStoredToken<'_> {
    /// Observer only for the existing immutable direct self route's scope.
    /// The caller retains the actual matched credential and same connection;
    /// there is no user ID, role, service-account flag or capability input.
    pub(crate) fn observe_self_display(
        &self,
        db: &Connection,
        now: f64,
    ) -> Result<SelfDisplay, StoredTokenError> {
        use SelfDisplay::*;
        if !std::ptr::eq(self.db, db) || !now.is_finite() {
            return Ok(Unavailable);
        }
        if !db.query_row("PRAGMA query_only", [], |r| r.get::<_, bool>(0))?
            && !db.is_readonly("main")?
        {
            return Ok(Unavailable);
        }
        let snapshot = db.unchecked_transaction()?;
        let result: Result<SelfDisplay, StoredTokenError> = (|| {
            // Legacy GET outer scope precedes the authenticated read-only
            // gate; reuse the exact same receipt/connection and fixed path.
            for stage in [StoredHttpStage::GetOuter, StoredHttpStage::GetAuthenticated] {
                match self.observe_http_refusal(db, now, stage, "/v1/connection-principal") {
                    Ok(StoredGateObservation::Observed(
                        RestrictionRefusalObservation::Refused(error),
                    )) => return Ok(Refused(error.error)),
                    Ok(StoredGateObservation::Observed(
                        RestrictionRefusalObservation::NoRefusalObserved,
                    )) => (),
                    _ => return Ok(Unavailable),
                }
            }
            // Actual legacy stored access-token authentication constructs
            // service_account=false (UserPrincipal default). Only full
            // personal and userio OAuth scopes are direct user observations.
            if !matches!(
                self.metadata.scope(),
                Scope::PersonalFull | Scope::OAuthUserio
            ) {
                return Ok(Unavailable);
            }
            if validate_preference_schema(&snapshot).is_err() {
                return Ok(Unavailable);
            }
            let raw: Option<String> = snapshot.query_row(
                "SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key='capability:read' COLLATE BINARY",
                [self.metadata.owner_id()],|r|r.get(0),
            ).optional()?;
            if !self.still_matches(now)? {
                return Ok(Unavailable);
            }
            Ok(Metadata(
                json!({"user_id":self.metadata.owner_id(),"username":self.metadata.username(),"can_manage":project_capability_status(raw.as_deref())}),
            ))
        })();
        snapshot.rollback()?;
        let result = result?;
        if matches!(result, Metadata(_)) && !self.still_matches(now)? {
            return Ok(Unavailable);
        }
        Ok(result)
    }
}

#[cfg(test)]
#[path = "stored_self_display_tests.rs"]
mod tests;
