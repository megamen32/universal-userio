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
    /// Actual primary MCP full personal profile metadata, not the narrower
    /// HTTP incoming-only projection below. The caller must retain matching
    /// verified full-personal receipts and their same read-only snapshot.
    pub(crate) fn owner_primary_profile_shares_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> rusqlite::Result<Value> {
        self.profile_shares_in_snapshot(owner, snapshot, false)
    }

    /// Existing verified full-personal direct REST admission only.
    pub(crate) fn owner_incoming_profile_shares_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> rusqlite::Result<Value> {
        self.profile_shares_in_snapshot(owner, snapshot, true)
    }

    fn validate_profile_share_snapshot(
        &self,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> rusqlite::Result<()> {
        if !std::ptr::eq(&self.connection, &**snapshot)
            || snapshot.is_autocommit()
            || !self.connection.is_readonly("main")?
            || !snapshot.query_row("PRAGMA query_only", [], |row| row.get::<_, bool>(0))?
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
        // Exact existing legacy ProfileSharing initializer's table. Never
        // create it from a read request or select unverified peers/identity.
        const LEGACY: &str = "CREATE TABLE profile_shares
            (id TEXT PRIMARY KEY, owner_id TEXT NOT NULL, grantee_id TEXT NOT NULL,
             account_ref TEXT NOT NULL, folder_id INTEGER NOT NULL, peers TEXT NOT NULL,
             created_at REAL NOT NULL, revoked_at REAL)";
        let definition: String = snapshot.query_row(
            "SELECT sql FROM main.sqlite_schema WHERE name='profile_shares' COLLATE BINARY
             AND type='table' COLLATE BINARY AND tbl_name='profile_shares' COLLATE BINARY",
            [],
            |row| row.get(0),
        )?;
        let normalized = |sql: &str| {
            sql.chars()
                .filter(|ch| !ch.is_ascii_whitespace())
                .collect::<String>()
                .to_ascii_lowercase()
        };
        if normalized(&definition) != normalized(LEGACY) {
            return Err(rusqlite::Error::InvalidQuery);
        }
        Ok(())
    }

    /// The caller retains the existing dual PersonalFull owner admission.
    /// A grantee is not the grant's audit owner, even after revocation.
    pub(crate) fn owner_primary_profile_audit_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        snapshot: &rusqlite::Transaction<'_>,
        share_id: Option<&str>,
    ) -> rusqlite::Result<Value> {
        self.validate_profile_share_snapshot(snapshot)?;
        let owned: bool = snapshot.query_row(
            "SELECT EXISTS(SELECT 1 FROM main.profile_shares
             WHERE id=?1 COLLATE BINARY AND owner_id=?2 COLLATE BINARY)",
            params![share_id, owner.user_id()],
            |row| row.get(0),
        )?;
        if !owned {
            return Ok(json!({"ok":false,"error":"share_not_found"}));
        }
        const LEGACY: &str = "CREATE TABLE profile_share_audit
            (id INTEGER PRIMARY KEY AUTOINCREMENT, share_id TEXT NOT NULL,
             actor_id TEXT NOT NULL, operation TEXT NOT NULL, outcome TEXT NOT NULL,
             action_id TEXT, at REAL NOT NULL)";
        let definition: String = snapshot.query_row(
            "SELECT sql FROM main.sqlite_schema WHERE name='profile_share_audit' COLLATE BINARY
             AND type='table' COLLATE BINARY AND tbl_name='profile_share_audit' COLLATE BINARY",
            [],
            |row| row.get(0),
        )?;
        let normalized = |sql: &str| {
            sql.chars().filter(|ch| !ch.is_ascii_whitespace())
                .collect::<String>().to_ascii_lowercase()
        };
        if normalized(&definition) != normalized(LEGACY) {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let mut statement = snapshot.prepare(
            "SELECT actor_id,operation,outcome,action_id,at
             FROM main.profile_share_audit
             WHERE share_id=?1 COLLATE BINARY ORDER BY id DESC LIMIT 200"
        )?;
        let rows = statement.query_map([share_id], |row| {
            let at: f64 = row.get(4)?;
            if !at.is_finite() {
                return Err(rusqlite::Error::InvalidQuery);
            }
            Ok(json!({"actor_id":row.get::<_, String>(0)?,
                "operation":row.get::<_, String>(1)?,"outcome":row.get::<_, String>(2)?,
                "action_id":row.get::<_, Option<String>>(3)?,"at":at}))
        })?;
        let events = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({"ok":true,"events":events}))
    }

    fn profile_shares_in_snapshot(
        &self,
        owner: &AdmittedOwner<'_>,
        snapshot: &rusqlite::Transaction<'_>,
        incoming_only: bool,
    ) -> rusqlite::Result<Value> {
        self.validate_profile_share_snapshot(snapshot)?;
        // The REST list selects only active incoming metadata; the MCP
        // list retains incoming/outgoing and revoked. Neither reads peers.
        let sql = if incoming_only {
            "SELECT id,owner_id,grantee_id,account_ref,folder_id,revoked_at
             FROM main.profile_shares
             WHERE grantee_id=?1 COLLATE BINARY AND revoked_at IS NULL
             ORDER BY created_at"
        } else {
            "SELECT id,owner_id,grantee_id,account_ref,folder_id,revoked_at
             FROM main.profile_shares
             WHERE owner_id=?1 COLLATE BINARY OR grantee_id=?1 COLLATE BINARY
             ORDER BY created_at"
        };
        let mut statement = snapshot.prepare(sql)?;
        let rows = statement.query_map([owner.user_id()], |row| {
            let revoked: Option<f64> = row.get(5)?;
            if revoked.is_some_and(|value| !value.is_finite()) {
                return Err(rusqlite::Error::InvalidQuery);
            }
            Ok(json!({
                "id":row.get::<_, String>(0)?,
                "owner_id":row.get::<_, String>(1)?,
                "grantee_id":row.get::<_, String>(2)?,
                "account_ref":row.get::<_, String>(3)?,
                "folder_id":row.get::<_, i64>(4)?,
                "revoked_at":revoked,
            }))
        })?;
        let shares = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({"ok":true,"shares":shares}))
    }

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
