//! Actual local raw JSON password login on the activated retained writer.
//! The existing password verifier and stored bearer matcher remain the
//! only credential checks. No external/login-code/provider grant or route.
use super::{raw_http_head::PendingPrimaryMcp, NativeReadReply};
use crate::{
    password_verification::{verify_password, PasswordRecord},
    private_stored_token::{match_stored_bearer, Scope},
    private_token_digest::credential_digest,
    ReadStore,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ring::rand::{SecureRandom, SystemRandom};
use rusqlite::{params, Connection, TransactionBehavior};
use serde::Deserialize;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Deserialize)]
pub(super) struct Login {
    #[serde(default)]
    pub(super) username: String,
    #[serde(default)]
    pub(super) password: String,
}

#[derive(PartialEq, Eq)]
pub(super) struct PasswordRow {
    pub(super) id: String,
    pub(super) username: String,
    pub(super) role: String,
    salt: Vec<u8>,
    expected: Vec<u8>,
    iterations: i64,
    auth_kind: Option<String>,
}
impl PasswordRow {
    fn record(&self) -> PasswordRecord<'_> {
        PasswordRecord {
            salt: &self.salt,
            expected: &self.expected,
            iterations: self.iterations,
            auth_kind: self.auth_kind.as_deref(),
        }
    }
}
pub(super) fn selected_password_row(
    db: &Connection,
    name: &str,
) -> Result<Option<PasswordRow>, ()> {
    let mut statement = db
        .prepare(
            "SELECT id,username,role,password_salt,password_hash,password_iterations,auth_kind
        FROM main.users WHERE username=?1 COLLATE NOCASE LIMIT 2",
        )
        .map_err(|_| ())?;
    let mut rows = statement.query([name.trim()]).map_err(|_| ())?;
    let first = rows
        .next()
        .map_err(|_| ())?
        .map(|row| {
            Ok::<_, rusqlite::Error>(PasswordRow {
                id: row.get(0)?,
                username: row.get(1)?,
                role: row.get(2)?,
                salt: row.get(3)?,
                expected: row.get(4)?,
                iterations: row.get(5)?,
                auth_kind: row.get(6)?,
            })
        })
        .transpose()
        .map_err(|_| ())?;
    if rows.next().map_err(|_| ())?.is_some() {
        return Err(());
    }
    Ok(first)
}

pub(super) fn now() -> Result<f64, ()> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .map_err(|_| ())
}
fn fresh_token() -> Result<(String, String), ()> {
    let rng = SystemRandom::new();
    let mut bytes = [0u8; 32];
    let mut id = [0u8; 16];
    rng.fill(&mut bytes).map_err(|_| ())?;
    rng.fill(&mut id).map_err(|_| ())?;
    id[6] = (id[6] & 0x0f) | 0x40;
    id[8] = (id[8] & 0x3f) | 0x80;
    let token = format!("uio_{}", URL_SAFE_NO_PAD.encode(bytes));
    let identity = format!(
        "token_{}",
        id.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    Ok((identity, token))
}
fn verify_issued(
    db: &Connection,
    token: &str,
    id: &str,
    owner: &PasswordRow,
    stamp: f64,
) -> Result<(), ()> {
    let receipt = match_stored_bearer(db, token, stamp)
        .map_err(|_| ())?
        .ok_or(())?;
    let m = receipt.metadata();
    if m.owner_id() != owner.id
        || m.username() != owner.username
        || m.role() != owner.role
        || m.token_id() != id
        || !matches!(m.scope(), Scope::PersonalFull)
    {
        return Err(());
    }
    let digest = credential_digest(token);
    let exact:bool=db.query_row("SELECT count(*)=1 FROM main.api_tokens
        WHERE id=?1 COLLATE BINARY AND user_id=?2 COLLATE BINARY AND token_hash=?3 AND created_at=?4
        AND revoked_at IS NULL AND kind='personal' AND token_type='access'
        AND expires_at IS NULL AND oauth_client_id IS NULL AND scope IS NULL AND account_refs IS NULL",
        params![id,owner.id,digest.as_slice(),stamp],|r|r.get(0)).map_err(|_|())?;
    if !exact {
        return Err(());
    }
    Ok(())
}
pub(super) fn authenticated_password(
    db: &Connection,
    login: &Login,
) -> Result<Option<PasswordRow>, ()> {
    let row = selected_password_row(db, &login.username)?;
    let comparison =
        verify_password(&login.password, row.as_ref().map(PasswordRow::record)).map_err(|_| ())?;
    let Some(owner) = row.filter(|_| comparison.is_some()) else {
        return Ok(None);
    };
    if owner.id.trim().is_empty()
        || owner.username.trim().is_empty()
        || owner.id.chars().any(char::is_control)
        || owner.username.chars().any(char::is_control)
        || !matches!(owner.role.as_str(), "user" | "owner")
    {
        return Err(());
    }
    Ok(Some(owner))
}
fn issue(
    store: &ReadStore,
    writer: &mut Connection,
    login: Login,
) -> Result<Option<NativeReadReply>, ()> {
    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| ())?;
    let Some(owner) = authenticated_password(&tx, &login)? else {
        tx.rollback().map_err(|_| ())?;
        return Ok(None);
    };
    let stamp = now()?;
    let (id, token) = fresh_token()?;
    let digest = credential_digest(&token);
    let inserted = tx
        .execute(
            "INSERT INTO main.api_tokens
        (id,user_id,token_hash,created_at,revoked_at,kind,token_type)
        VALUES(?1,?2,?3,?4,NULL,'personal','access')",
            params![id, owner.id, digest.as_slice(), stamp],
        )
        .map_err(|_| ())?;
    if inserted != 1 || selected_password_row(&tx, &login.username)?.as_ref() != Some(&owner) {
        return Err(());
    }
    verify_issued(&tx, &token, &id, &owner, stamp)?;
    tx.commit().map_err(|_| ())?;
    // The raw token never leaves custody unless the actual writer commit
    // and both retained connections observe the exact stored token and user.
    verify_issued(writer, &token, &id, &owner, stamp)?;
    verify_issued(&store.connection, &token, &id, &owner, stamp)?;
    Ok(Some(NativeReadReply {
        status: 200,
        body: json!({"token":token,"token_type":"Bearer",
        "user":{"id":owner.id,"username":owner.username,"role":owner.role}}),
    }))
}

pub(super) fn serve_password_login(
    pending: PendingPrimaryMcp<'_>,
    store: &ReadStore,
    writer: &mut Connection,
) -> NativeReadReply {
    let head = pending.head();
    let value = |name: &str| {
        head.header_pairs()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    };
    if value("Origin").is_some_and(|s| !s.is_empty())
        || value("Authorization").is_some()
        || !matches!(value("Sec-Fetch-Site"), None | Some("same-origin" | "none"))
        || value("Content-Type") != Some("application/json")
    {
        return NativeReadReply {
            status: 403,
            body: json!({"error":"forbidden"}),
        };
    }
    let invalid = || NativeReadReply {
        status: 401,
        body: json!({"error":"invalid credentials"}),
    };
    let message = match pending.read_body() {
        Ok(v) => v,
        Err(error) => return super::receive_refusal(error),
    };
    let login = match serde_json::from_slice::<Login>(message.body()) {
        Ok(v) => v,
        Err(_) => return invalid(),
    };
    match issue(store, writer, login) {
        Ok(Some(reply)) => reply,
        Ok(None) => invalid(),
        // No reflected credential, underlying database exception or retry.
        Err(()) => NativeReadReply {
            status: 503,
            body: json!({"error":"login service unavailable"}),
        },
    }
}
