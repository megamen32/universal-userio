//! Private stored bearer verifier candidate, without a public listener,
//! credential issuance, provider, or authority conversion. A token identifier
//! is never an input credential. Existing ID recheck is bound to the exact
//! previous matched receipt and same connection. No raw bearer is retained.
use crate::private_token_digest::credential_digest;
use rusqlite::{params, Connection};
use serde::Deserialize;
use std::collections::BTreeSet;
use userio_core::{
    observe_stored_http_refusal, observe_stored_mcp_refusal, HttpRestrictionRefusal,
    RestrictionRefusalObservation, StoredHttpStage, StoredRestrictionScope,
};

#[derive(Debug)]
pub(crate) enum StoredTokenError {
    InvalidClock,
    UnsupportedMetadata,
    Storage(rusqlite::Error),
}
impl From<rusqlite::Error> for StoredTokenError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Storage(value)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Access {
    ReadOnly,
    ReadWrite,
}
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChatGrant {
    pub(crate) conversation_id: String,
    pub(crate) access: Access,
}
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AccountGrant {
    pub(crate) account_ref: String,
    pub(crate) access: Access,
    #[serde(deserialize_with = "required_nullable_chats")]
    pub(crate) chats: Option<Vec<ChatGrant>>,
    #[serde(default)]
    pub(crate) telegram_admin: bool,
    #[serde(default)]
    pub(crate) dion_admin: bool,
}

fn required_nullable_chats<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<ChatGrant>>, D::Error> {
    Option::<Vec<ChatGrant>>::deserialize(d)
}

/// Typed legacy selection metadata, not permission to act on a route.
#[derive(Clone, Eq, PartialEq)]
pub(crate) enum Scope {
    PersonalFull,
    PersonalReadOnly,
    LegacyTelegramAdmin(Vec<String>),
    MessengerActions(Vec<String>),
    MeetingRecorder,
    ScopedMessenger(Vec<AccountGrant>),
    OAuthUserio,
}

/// Verified-match result retains exact owner metadata and token scope, but
/// does not create AdmittedOwner, a capability mask, or an active session.
/// No Debug impl or serialization to prevent accidental exposure.
#[derive(Clone, Eq, PartialEq)]
pub(crate) struct StoredTokenMetadata {
    owner_id: String,
    username: String,
    role: String,
    token_id: String,
    scope: Scope,
    oauth_client_id: Option<String>,
    oauth_connection_id: Option<String>,
}

impl StoredTokenMetadata {
    pub(crate) fn owner_id(&self) -> &str {
        &self.owner_id
    }
    pub(crate) fn username(&self) -> &str {
        &self.username
    }
    pub(crate) fn role(&self) -> &str {
        &self.role
    }
    pub(crate) fn token_id(&self) -> &str {
        &self.token_id
    }
    pub(crate) fn scope(&self) -> &Scope {
        &self.scope
    }
}

struct Row {
    owner_id: String,
    username: String,
    role: String,
    token_id: String,
    kind: String,
    scope: Option<String>,
    account_refs: Option<String>,
    expires_at: Option<f64>,
    oauth_client_id: Option<String>,
    oauth_connection_id: Option<String>,
    hidden_chats: Option<String>,
}
impl Row {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            owner_id: row.get(0)?,
            username: row.get(1)?,
            role: row.get(2)?,
            token_id: row.get(3)?,
            kind: row.get(4)?,
            scope: row.get(5)?,
            account_refs: row.get(6)?,
            expires_at: row.get(7)?,
            oauth_client_id: row.get(8)?,
            oauth_connection_id: row.get(9)?,
            hidden_chats: row.get(10)?,
        })
    }

    fn project(self, now: f64) -> Result<StoredTokenMetadata, StoredTokenError> {
        let invalid = StoredTokenError::UnsupportedMetadata;
        if [&self.owner_id, &self.username, &self.role, &self.token_id]
            .iter()
            .any(|s| s.is_empty())
            || self.expires_at.is_some_and(|t| !t.is_finite() || t <= now)
        {
            return Err(invalid);
        }
        // A native read route cannot yet enforce hidden-conversation visibility.
        // Never project a more powerful principal or turn this into a no-match
        // that would let the next verifier accept the same request.
        let hidden: Vec<String> = serde_json::from_str(
            self.hidden_chats
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or("[]"),
        )
        .map_err(|_| StoredTokenError::UnsupportedMetadata)?;
        if !hidden.is_empty()
            || (self.kind == "oauth"
                && (self.oauth_client_id.as_deref().is_none_or(str::is_empty)
                    || self
                        .oauth_connection_id
                        .as_deref()
                        .is_none_or(str::is_empty)))
        {
            return Err(invalid);
        }
        let no_refs = self.account_refs.as_deref().is_none_or(|s| s.is_empty());
        // Only supported, explicit legacy shapes. Malformed or unknown stored
        // metadata is an error, never unrestricted owner or resolver fallback.
        let scope = match (self.kind.as_str(), self.scope.as_deref()) {
            ("personal", None | Some("full_access")) if no_refs => Scope::PersonalFull,
            ("personal", Some("read_only")) if no_refs => Scope::PersonalReadOnly,
            ("personal", Some("meeting_recording")) if no_refs => Scope::MeetingRecorder,
            ("personal", Some("telegram_admin")) => {
                Scope::LegacyTelegramAdmin(refs(self.account_refs.as_deref())?)
            }
            ("personal", Some("messenger_actions")) => {
                Scope::MessengerActions(refs(self.account_refs.as_deref())?)
            }
            ("personal", Some("scoped_messenger")) => {
                Scope::ScopedMessenger(grants(self.account_refs.as_deref())?)
            }
            ("oauth", Some("userio")) if no_refs => Scope::OAuthUserio,
            _ => return Err(invalid),
        };
        Ok(StoredTokenMetadata {
            owner_id: self.owner_id,
            username: self.username,
            role: self.role,
            token_id: self.token_id,
            scope,
            oauth_client_id: self.oauth_client_id,
            oauth_connection_id: self.oauth_connection_id,
        })
    }
}

fn refs(raw: Option<&str>) -> Result<Vec<String>, StoredTokenError> {
    let refs: Vec<String> = serde_json::from_str(raw.filter(|s| !s.is_empty()).unwrap_or("[]"))
        .map_err(|_| StoredTokenError::UnsupportedMetadata)?;
    let mut seen = BTreeSet::new();
    if refs.len() > 16 || refs.iter().any(|r| r.is_empty() || !seen.insert(r)) {
        return Err(StoredTokenError::UnsupportedMetadata);
    }
    // Empty remains an explicit restricted empty set, never absent scope.
    Ok(refs)
}

fn grants(raw: Option<&str>) -> Result<Vec<AccountGrant>, StoredTokenError> {
    let grants: Vec<AccountGrant> =
        serde_json::from_str(raw.filter(|s| !s.is_empty()).unwrap_or("[]"))
            .map_err(|_| StoredTokenError::UnsupportedMetadata)?;
    let mut seen = BTreeSet::new();
    if grants.len() > 64
        || grants.iter().any(|g| {
            if g.account_ref.is_empty()
                || !seen.insert(&g.account_ref)
                || (g.dion_admin && (g.access != Access::ReadWrite || g.chats.is_some()))
            {
                return true;
            }
            g.chats.as_ref().is_some_and(|chats| {
                let mut ids = BTreeSet::new();
                chats.is_empty()
                    || chats.len() > 256
                    || chats.iter().any(|c| {
                        c.conversation_id.is_empty()
                            || !ids.insert(&c.conversation_id)
                            || (g.access == Access::ReadOnly && c.access != Access::ReadOnly)
                    })
            })
        })
    {
        return Err(StoredTokenError::UnsupportedMetadata);
    }
    Ok(grants)
}

const MATCH_DIGEST: &str =
    "SELECT u.id,u.username,u.role,t.id,t.kind,t.scope,t.account_refs,t.expires_at,t.oauth_client_id,c.id,
       CASE WHEN t.kind='oauth' AND c.legacy=0 THEN c.hidden_chats ELSE t.hidden_chats END
FROM main.api_tokens t JOIN main.users u ON u.id=t.user_id COLLATE BINARY
LEFT JOIN main.oauth_connections c ON c.id=t.oauth_connection_id AND c.user_id=t.user_id AND c.client_id=t.oauth_client_id
WHERE t.token_hash=?1 AND t.revoked_at IS NULL AND t.token_type='access'
  AND t.kind<>'task_mandate' AND (t.kind<>'oauth' OR c.id IS NOT NULL)
  AND (t.expires_at IS NULL OR t.expires_at>?2)";
const RECHECK_ID: &str =
    "SELECT u.id,u.username,u.role,t.id,t.kind,t.scope,t.account_refs,t.expires_at,t.oauth_client_id,c.id,
       CASE WHEN t.kind='oauth' AND c.legacy=0 THEN c.hidden_chats ELSE t.hidden_chats END
FROM main.api_tokens t JOIN main.users u ON u.id=t.user_id COLLATE BINARY
LEFT JOIN main.oauth_connections c ON c.id=t.oauth_connection_id AND c.user_id=t.user_id AND c.client_id=t.oauth_client_id
WHERE t.id=?1 COLLATE BINARY AND t.token_hash=?3 AND t.revoked_at IS NULL AND t.token_type='access'
  AND t.kind<>'task_mandate' AND (t.kind<>'oauth' OR c.id IS NOT NULL)
  AND (t.expires_at IS NULL OR t.expires_at>?2)";

/// The trusted store must resolve a current matched receipt first. Unlike
/// NoRefusalObserved, Unavailable means the negative gate did not run at
/// all. Neither result grants admission or authorizes a route or tool.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StoredGateObservation<T> {
    Unavailable,
    Observed(RestrictionRefusalObservation<T>),
}

#[derive(Debug)]
pub(crate) enum StoredTokenGateError {
    StoreMismatch,
    Verification(StoredTokenError),
}

/// Receipt bound to exactly the connection which performed bearer matching.
/// Only this module can construct one. Metadata is not an admitted owner.
pub(crate) struct VerifiedStoredToken<'s> {
    db: &'s Connection,
    metadata: StoredTokenMetadata,
    digest: [u8; 32],
}
impl<'s> VerifiedStoredToken<'s> {
    /// ID-only recheck is intentionally not exposed without the previous
    /// matched receipt. Changed scope/owner/role or revoked/expired => false.
    pub(crate) fn still_matches(&self, now: f64) -> Result<bool, StoredTokenError> {
        if !now.is_finite() {
            return Err(StoredTokenError::InvalidClock);
        }
        let mut stmt = self.db.prepare(RECHECK_ID)?;
        let current = read_unique(
            &mut stmt,
            params![self.metadata.token_id, now, self.digest.as_slice()],
            now,
        )?;
        Ok(current.as_ref() == Some(&self.metadata))
    }
    /// Compare the actual framed bearer against this already matched
    /// receipt, without exposing or retaining the raw input.
    pub(crate) fn matches_presented_bearer(&self, bearer: &str) -> bool {
        self.digest == credential_digest(bearer)
    }

    pub(crate) fn metadata(&self) -> &StoredTokenMetadata {
        &self.metadata
    }

    /// Derive the pure negative-only input only from a freshly rechecked
    /// matched receipt on the exact same connection. No raw request flags,
    /// alternate owner, caller-provided capability mask or fallback scope.
    fn current_gate_scope(
        &self,
        connection: &Connection,
        now: f64,
    ) -> Result<Option<StoredRestrictionScope>, StoredTokenGateError> {
        if !std::ptr::eq(self.db, connection) {
            return Err(StoredTokenGateError::StoreMismatch);
        }
        let Some(facts) = self
            .restriction_facts(now)
            .map_err(StoredTokenGateError::Verification)?
        else {
            return Ok(None);
        };
        Ok(Some(match facts.metadata().scope() {
            Scope::PersonalFull => StoredRestrictionScope::PersonalFull,
            Scope::PersonalReadOnly => StoredRestrictionScope::PersonalReadOnly,
            Scope::LegacyTelegramAdmin(_) => StoredRestrictionScope::LegacyTelegramAdmin,
            Scope::MessengerActions(_) => StoredRestrictionScope::MessengerActions,
            Scope::MeetingRecorder => StoredRestrictionScope::MeetingRecorder,
            Scope::ScopedMessenger(_) => StoredRestrictionScope::ScopedMessenger,
            Scope::OAuthUserio => StoredRestrictionScope::OAuthUserio,
        }))
    }

    /// The caller's actual legacy boundary must already have selected the
    /// canonical path and exact outer/authenticated stage. This only records
    /// a restriction refusal, never an owner, admission or route decision.
    pub(crate) fn observe_http_refusal(
        &self,
        connection: &Connection,
        now: f64,
        stage: StoredHttpStage,
        parsed_path: &str,
    ) -> Result<StoredGateObservation<HttpRestrictionRefusal>, StoredTokenGateError> {
        let Some(scope) = self.current_gate_scope(connection, now)? else {
            return Ok(StoredGateObservation::Unavailable);
        };
        Ok(StoredGateObservation::Observed(
            observe_stored_http_refusal(scope, stage, parsed_path),
        ))
    }

    /// Observe only the legacy MCP restricted tail. The original exact
    /// grants remain on this receipt for later checks; this deliberately
    /// does not infer a grant, capability, or tool permission from the tail.
    pub(crate) fn observe_mcp_tail_refusal(
        &self,
        connection: &Connection,
        now: f64,
        tool_name: &str,
    ) -> Result<StoredGateObservation<&'static str>, StoredTokenGateError> {
        let Some(scope) = self.current_gate_scope(connection, now)? else {
            return Ok(StoredGateObservation::Unavailable);
        };
        Ok(StoredGateObservation::Observed(observe_stored_mcp_refusal(
            scope, tool_name,
        )))
    }

    /// The private counterpart of the existing legacy token restriction
    /// projection. Recheck this exact matched receipt on its own connection
    /// before exposing facts; false, invalid metadata or storage errors
    /// never produce an unrestricted or different identity.
    pub(crate) fn restriction_facts(
        &self,
        now: f64,
    ) -> Result<Option<StoredTokenRestrictionFacts<'_, 's>>, StoredTokenError> {
        if self.still_matches(now)? {
            Ok(Some(StoredTokenRestrictionFacts { receipt: self }))
        } else {
            Ok(None)
        }
    }
}

/// Read-only snapshot of restriction facts carried by an already matched
/// receipt. Not an admitted principal or permission to invoke any action.
/// It cannot be constructed from an owner ID, raw input, or boolean flags,
/// and does not outlive the borrowed receipt. Any later use that needs
/// current identity must recheck the same underlying receipt again.
pub(crate) struct StoredTokenRestrictionFacts<'r, 's> {
    receipt: &'r VerifiedStoredToken<'s>,
}

impl StoredTokenRestrictionFacts<'_, '_> {
    pub(crate) fn metadata(&self) -> &StoredTokenMetadata {
        self.receipt.metadata()
    }

    pub(crate) fn token_id(&self) -> &str {
        self.receipt.metadata.token_id()
    }

    pub(crate) fn still_matches(&self, now: f64) -> Result<bool, StoredTokenError> {
        self.receipt.still_matches(now)
    }

    pub(crate) fn read_only(&self) -> bool {
        matches!(
            self.receipt.metadata.scope(),
            Scope::PersonalReadOnly | Scope::LegacyTelegramAdmin(_)
        )
    }

    pub(crate) fn meeting_recorder(&self) -> bool {
        matches!(self.receipt.metadata.scope(), Scope::MeetingRecorder)
    }

    /// Preserve absence versus an explicitly assigned empty set. Scoped
    /// messenger accounts retain the order of the stored exact grants.
    pub(crate) fn messenger_accounts(&self) -> Option<Vec<&str>> {
        match self.receipt.metadata.scope() {
            Scope::LegacyTelegramAdmin(accounts) | Scope::MessengerActions(accounts) => {
                Some(accounts.iter().map(String::as_str).collect())
            }
            Scope::ScopedMessenger(grants) => Some(
                grants
                    .iter()
                    .map(|grant| grant.account_ref.as_str())
                    .collect(),
            ),
            Scope::PersonalFull
            | Scope::PersonalReadOnly
            | Scope::MeetingRecorder
            | Scope::OAuthUserio => None,
        }
    }

    /// Account/chat restrictions and admin flags remain the original typed
    /// grants, including an explicit empty grant list. No flattening or
    /// interpretation as an action capability occurs in this projection.
    pub(crate) fn messenger_grants(&self) -> Option<&[AccountGrant]> {
        match self.receipt.metadata.scope() {
            Scope::ScopedMessenger(grants) => Some(grants.as_slice()),
            Scope::PersonalFull
            | Scope::PersonalReadOnly
            | Scope::LegacyTelegramAdmin(_)
            | Scope::MessengerActions(_)
            | Scope::MeetingRecorder
            | Scope::OAuthUserio => None,
        }
    }
}

fn read_unique(
    stmt: &mut rusqlite::Statement<'_>,
    params: impl rusqlite::Params,
    now: f64,
) -> Result<Option<StoredTokenMetadata>, StoredTokenError> {
    if !now.is_finite() {
        return Err(StoredTokenError::InvalidClock);
    }
    let mut rows = stmt.query(params)?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let metadata = Row::read(row)?.project(now)?;
    if rows.next()?.is_some() {
        return Err(StoredTokenError::UnsupportedMetadata);
    }
    Ok(Some(metadata))
}

/// Source-only candidate; no production caller. The caller must pass the
/// trusted received credential and current time. No fallback from errors,
/// default owner, token ID authentication or credential retention.
pub(crate) fn match_stored_bearer<'s>(
    db: &'s Connection,
    raw_bearer: &str,
    now: f64,
) -> Result<Option<VerifiedStoredToken<'s>>, StoredTokenError> {
    if !now.is_finite() {
        return Err(StoredTokenError::InvalidClock);
    }
    let digest = credential_digest(raw_bearer);
    let mut stmt = db.prepare(MATCH_DIGEST)?;
    Ok(
        read_unique(&mut stmt, params![digest.as_slice(), now], now)?.map(|metadata| {
            VerifiedStoredToken {
                db,
                metadata,
                digest,
            }
        }),
    )
}

#[cfg(test)]
#[path = "private_stored_token_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "private_stored_token_gate_tests.rs"]
mod gate_tests;

// Existing direct stored-token self metadata; no route or authority receipt.
#[path = "stored_self_display.rs"]
pub(crate) mod self_display;
