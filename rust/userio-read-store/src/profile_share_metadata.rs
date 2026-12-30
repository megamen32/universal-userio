//! Private display-only GET /v1/profile-shares contract. The legacy HTTP
//! path lists only active incoming share metadata after the full-profile
//! check. This does not read peer grants, validate live folders or accounts,
//! authorize a share, create/revoke it, audit it, or execute a shared call.
//! No schema initialization, credential, provider, or listener is supplied.
use crate::{private_read_target::parse_read_target, AdmittedOwner, ReadStore};
use rusqlite::params;
use serde_json::{json, Value};

#[derive(Debug)]
enum ProfileShareReadError {
    AdmissionUnavailable,
    ScopeMismatch,
    InvalidTarget,
    Storage(rusqlite::Error),
}

impl From<rusqlite::Error> for ProfileShareReadError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error)
    }
}

/// Actual existing outer authority must first admit the exact raw direct
/// profile request. Its full-profile subdecision is distinct from a
/// service/read-only/scoped/recorder denial. No production constructor here.
enum VerifiedFullProfile<'a> {
    Full(&'a AdmittedOwner<'a>),
    FullProfileRequired,
}

struct BoundProfileShareRead<'s, 'a, 'r> {
    store: &'s ReadStore,
    method: &'r str,
    raw_target: &'r str,
    decision: VerifiedFullProfile<'a>,
}

/// Existing HTTP presentation only. The numeric status/headers are not
/// served by a listener and the listed metadata cannot be used as a grant.
#[derive(Debug, PartialEq)]
struct ProfileShareProjection {
    status: u16,
    body: Value,
    cache_control: &'static str,
}

impl ProfileShareProjection {
    fn legacy(status: u16, body: Value) -> Self {
        Self {
            status,
            body,
            cache_control: "no-store",
        }
    }
}

impl ReadStore {
    fn profile_share_metadata(
        &self,
        method: &str,
        raw_target: &str,
        fact: Option<BoundProfileShareRead<'_, '_, '_>>,
    ) -> Result<ProfileShareProjection, ProfileShareReadError> {
        let fact = fact.ok_or(ProfileShareReadError::AdmissionUnavailable)?;
        if method != "GET"
            || fact.method != method
            || fact.raw_target != raw_target
            || !std::ptr::eq(fact.store, self)
        {
            return Err(ProfileShareReadError::ScopeMismatch);
        }
        let target =
            parse_read_target(raw_target).map_err(|_| ProfileShareReadError::InvalidTarget)?;
        if target.path != "/v1/profile-shares" {
            return Err(ProfileShareReadError::InvalidTarget);
        }
        let owner = match fact.decision {
            VerifiedFullProfile::Full(owner) => owner,
            VerifiedFullProfile::FullProfileRequired => {
                return Ok(ProfileShareProjection::legacy(
                    403,
                    json!({"ok":false,"error":"full_profile_required"}),
                ));
            }
        };
        // This is the legacy list plus its exact HTTP incoming/unrevoked
        // filter pushed into SELECT. Never select outgoing, revoked, foreign,
        // peer lists, audit rows, or profile/account credentials. The legacy
        // ORDER BY created_at leaves ties unspecified; do not invent a tie key.
        let snapshot = self.connection.unchecked_transaction()?;
        let shares = {
            let mut statement = snapshot.prepare(
                "SELECT id,owner_id,grantee_id,account_ref,folder_id,revoked_at
                 FROM profile_shares WHERE grantee_id=?1 AND revoked_at IS NULL
                 ORDER BY created_at",
            )?;
            let rows = statement.query_map(params![owner.user_id()], |row| {
                Ok(json!({
                    "id":row.get::<_, String>(0)?,
                    "owner_id":row.get::<_, String>(1)?,
                    "grantee_id":row.get::<_, String>(2)?,
                    "account_ref":row.get::<_, String>(3)?,
                    "folder_id":row.get::<_, i64>(4)?,
                    "revoked_at":row.get::<_, Option<f64>>(5)?,
                }))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        snapshot.commit()?;
        Ok(ProfileShareProjection::legacy(
            200,
            json!({"ok":true,"shares":shares}),
        ))
    }
}

#[cfg(test)]
#[path = "profile_share_metadata_tests.rs"]
mod tests;
