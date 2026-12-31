//! Actual fixed configured Telegram passive inbound registration custody.
//! The existing separate bearer is never a service/user/outbound credential.
//! No route activation, linked-account fallback or generic principal is minted.
use super::super::snapshot::{
    select_current_process_registry_config, SelectedRegistryProcessConfig,
};
use super::{current_process, normalize_token, protected_path, protected_read};
use crate::{
    auth_startup_config::SelectedAuthStartup, private_token_digest::credential_digest, ReadStore,
};
use rusqlite::{params, Connection};
use serde::Deserialize;
use std::collections::BTreeSet;
use subtle::ConstantTimeEq;

const INBOUND_NAME: &str = "USERIO_INBOUND_CONNECTORS";
// Exact fixed legacy connector_bindings.py top-level registered local
// factories. Their connector objects have no _token/_token_file fields;
// the actual HttpConnector token_file entries below supply that collision set.
const LOCAL_ADAPTERS: &[&str] = &[
    "matrix",
    "matrix-reply",
    "whatsapp",
    "whatsapp-reply",
    "max-reply",
    "dion-history",
    "vk-history",
    "vk-reply",
    "yandex-reply",
    "gmail-reply",
    "chatgpt-reply",
    "sms-reply",
    "dion-reply",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Config,
    Custody,
    Collision,
    Scope,
    Storage,
    Changed,
}
impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEntry {
    user_id: String,
    account_ref: String,
    token_file: String,
    #[serde(default, deserialize_with = "present_string")]
    scope: Option<String>,
    #[serde(default, deserialize_with = "present_string")]
    source_node: Option<String>,
    #[serde(default, deserialize_with = "present_peers")]
    peer_refs: Option<Vec<String>>,
}
fn present_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}
fn present_peers<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    Vec::<String>::deserialize(d).map(Some)
}
struct InboundEntry {
    user: String,
    account: String,
    path: String,
    archive: bool,
}
fn nonempty(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= 4096 && !raw.chars().any(char::is_control)
}
fn archive_account(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 128
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}
fn archive_peer(raw: &str) -> bool {
    raw.strip_prefix("phone:v1:").is_some_and(|v| {
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}
fn parse_inbound(raw: &str) -> Result<Vec<InboundEntry>, Error> {
    if raw.len() > 4 * 1024 * 1024 {
        return Err(Error::Config);
    }
    let rows: Vec<RawEntry> = serde_json::from_str(raw).map_err(|_| Error::Config)?;
    if rows.len() > 4096 {
        return Err(Error::Config);
    }
    let mut result = Vec::with_capacity(rows.len());
    let mut paths = BTreeSet::new();
    for row in rows {
        if !nonempty(&row.user_id)
            || !nonempty(&row.account_ref)
            || !nonempty(&row.token_file)
            || protected_path(&row.token_file).is_err()
            || !paths.insert(row.token_file.clone())
        {
            return Err(Error::Config);
        }
        let archive = match (&row.scope, &row.source_node, &row.peer_refs) {
            (None, None, None) => false,
            (Some(scope), Some(node), Some(peers))
                if scope == "phone-archive-v1"
                    && node == "server-44"
                    && archive_account(&row.account_ref)
                    && !peers.is_empty()
                    && peers.len() <= 4096
                    && peers.iter().all(|p| archive_peer(p))
                    && peers.iter().collect::<BTreeSet<_>>().len() == peers.len() =>
            {
                true
            }
            _ => return Err(Error::Config),
        };
        result.push(InboundEntry {
            user: row.user_id,
            account: row.account_ref,
            path: row.token_file,
            archive,
        });
    }
    Ok(result)
}
fn valid_inbound_token(token: &str) -> bool {
    !token.is_empty()
        && token.is_ascii()
        && !token
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
}
fn observe_token_digests(
    rows: &[InboundEntry],
    outbound: &[&str],
    mut read: impl FnMut(&str) -> Result<String, Error>,
    mut service_collision: impl FnMut(&str) -> Result<bool, Error>,
    mut stored_collision: impl FnMut(&str) -> Result<bool, Error>,
) -> Result<Vec<[u8; 32]>, Error> {
    // All registered outbound token files are read freshly, not just the
    // selected account. Local factories do not have top-level credential fields.
    let mut outbound_digests = BTreeSet::new();
    for path in outbound {
        outbound_digests.insert(credential_digest(&read(path)?));
    }
    let mut seen = BTreeSet::new();
    let mut digests = Vec::with_capacity(rows.len());
    for row in rows {
        let token = read(&row.path)?;
        if !valid_inbound_token(&token) {
            return Err(Error::Custody);
        }
        let digest = credential_digest(&token);
        if !seen.insert(digest)
            || outbound_digests.contains(&digest)
            || service_collision(&token)?
            || stored_collision(&token)?
        {
            return Err(Error::Collision);
        }
        digests.push(digest);
    }
    Ok(digests)
}
fn unique_match(digests: &[[u8; 32]], authorization: &str) -> Result<Option<usize>, Error> {
    if !authorization.is_ascii() {
        return Err(Error::Scope);
    }
    let Some(token) = authorization.strip_prefix("Bearer ") else {
        return Ok(None);
    };
    if !valid_inbound_token(token) {
        return Err(Error::Scope);
    }
    let digest = credential_digest(token);
    unique_digest(digests, &digest)
}
fn unique_digest(digests: &[[u8; 32]], digest: &[u8; 32]) -> Result<Option<usize>, Error> {
    let mut found = None;
    for (index, current) in digests.iter().enumerate() {
        if bool::from(current.ct_eq(digest)) && found.replace(index).is_some() {
            return Err(Error::Collision);
        }
    }
    Ok(found)
}
fn fixed_inbound() -> Result<Option<String>, Error> {
    std::env::var_os(INBOUND_NAME)
        .map(std::ffi::OsString::into_string)
        .transpose()
        .map_err(|_| Error::Config)
}
fn read_token(path: &str, process: super::ProcessIdentity) -> Result<String, Error> {
    let path = protected_path(path).map_err(|_| Error::Custody)?;
    let bytes = protected_read(path, process).map_err(|_| Error::Custody)?;
    normalize_token(bytes).map_err(|_| Error::Custody)
}
fn now() -> Result<f64, Error> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .map_err(|_| Error::Storage)
}
fn read_only(db: &Connection) -> Result<(), Error> {
    let query_only: bool = db.query_row("PRAGMA query_only", [], |row| row.get(0))?;
    if !query_only && !db.is_readonly("main")? {
        return Err(Error::Scope);
    }
    Ok(())
}
fn stored_collision(db: &Connection, token: &str, at: f64) -> Result<bool, Error> {
    // Exact legacy authenticate_token active access filter; malformed or
    // unknown DB read fails closed, not a bypass of a user collision.
    let digest = credential_digest(token);
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM main.api_tokens t JOIN main.users u ON u.id=t.user_id WHERE t.token_hash=?1 AND t.revoked_at IS NULL AND t.token_type='access' AND t.kind<>'task_mandate' AND (t.expires_at IS NULL OR t.expires_at>?2))",params![digest.as_slice(),at],|r|r.get(0))?)
}
#[derive(Eq, PartialEq)]
struct PassiveAccountFacts {
    user: String,
    username: String,
    role: String,
    account: String,
    display: String,
    reference: Option<String>,
}
fn observe_account(db: &Connection, entry: &InboundEntry) -> Result<PassiveAccountFacts, Error> {
    use Error::Scope;
    let mut statement=db.prepare("SELECT u.id,u.username,u.role,a.id,a.provider,a.enabled,a.can_read,a.display_name,a.credential_ref FROM main.users u JOIN main.provider_accounts a ON a.user_id=u.id WHERE u.id=?1 COLLATE BINARY AND a.id=?2 COLLATE BINARY LIMIT 2")?;
    let mut rows = statement.query(params![entry.user, entry.account])?;
    let row = rows.next()?.ok_or(Scope)?;
    let facts = PassiveAccountFacts {
        user: row.get(0)?,
        username: row.get(1)?,
        role: row.get(2)?,
        account: row.get(3)?,
        display: row.get(7)?,
        reference: row.get(8)?,
    };
    let (provider, enabled, can_read): (String, i64, i64) = (row.get(4)?, row.get(5)?, row.get(6)?);
    if facts.user != entry.user
        || facts.account != entry.account
        || provider != "telegram"
        || enabled != 1
        || can_read != 1
        || rows.next()?.is_some()
    {
        return Err(Scope);
    }
    let mut statement=db.prepare("SELECT u.id FROM main.settings s JOIN main.users u ON u.id=s.value WHERE s.key='service_owner_user_id' COLLATE BINARY LIMIT 2")?;
    let mut rows = statement.query([])?;
    let default: String = rows.next()?.ok_or(Scope)?.get(0)?;
    if default.is_empty() || rows.next()?.is_some() {
        return Err(Scope);
    }
    if facts.user != default {
        let allowed:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.channel_routes WHERE user_id=?1 COLLATE BINARY AND source='telegram' COLLATE BINARY AND route_id='telegram' COLLATE BINARY)",params![facts.user],|r|r.get(0))?;
        if !allowed {
            return Err(Scope);
        }
    }
    Ok(facts)
}

/// Exact selected fixed process registration, same actual readonly store and
/// selected auth startup. No token material retained or route authorization.
pub(crate) struct ConfiguredPassiveInboundRegistry<'a> {
    startup: &'a SelectedAuthStartup,
    store: &'a ReadStore,
    entries: Vec<InboundEntry>,
    outbound: SelectedRegistryProcessConfig,
}
impl<'a> ConfiguredPassiveInboundRegistry<'a> {
    pub(crate) fn select_current_process(
        startup: &'a SelectedAuthStartup,
        store: &'a ReadStore,
    ) -> Result<Self, Error> {
        read_only(&store.connection)?;
        let raw = fixed_inbound()?;
        if !startup.matches_selected_inbound_config(raw.as_deref()) {
            return Err(Error::Changed);
        }
        let entries = parse_inbound(raw.as_deref().unwrap_or("[]"))?;
        let outbound =
            select_current_process_registry_config(LOCAL_ADAPTERS).map_err(|_| Error::Config)?;
        let result = Self {
            startup,
            store,
            entries,
            outbound,
        };
        result.observe_current_tokens()?;
        Ok(result)
    }
    pub(crate) fn has_ordinary_passive_entry(&self) -> bool {
        self.entries.iter().any(|entry| !entry.archive)
    }
    fn observe_current_tokens(&self) -> Result<Vec<[u8; 32]>, Error> {
        read_only(&self.store.connection)?;
        let raw = fixed_inbound()?;
        if !self.startup.matches_selected_inbound_config(raw.as_deref()) {
            return Err(Error::Changed);
        }
        self.outbound
            .recheck_current_process()
            .map_err(|_| Error::Changed)?;
        let references = self
            .outbound
            .registered_token_file_references()
            .map_err(|_| Error::Config)?;
        let at = now()?;
        let process = current_process();
        let observed = observe_token_digests(
            &self.entries,
            &references,
            |path| read_token(path, process),
            |token| {
                self.startup
                    .match_service(&format!("Bearer {token}"))
                    .map(|m| m.is_some())
                    .map_err(|_| Error::Collision)
            },
            |token| stored_collision(&self.store.connection, token, at),
        )?;
        let raw = fixed_inbound()?;
        if !self.startup.matches_selected_inbound_config(raw.as_deref()) {
            return Err(Error::Changed);
        }
        self.outbound
            .recheck_current_process()
            .map_err(|_| Error::Changed)?;
        if current_process() != process {
            return Err(Error::Changed);
        }
        Ok(observed)
    }
    /// Only actual ordinary legacy POST /v1/messages, exactly one bearer.
    /// No match is not a generic principal/fallback grant. Archive tokens
    /// are distinct and never admitted into this passive Telegram path.
    pub(crate) fn authenticate_passive_telegram<'r>(
        &'r self,
        method: &str,
        path: &str,
        authorization: &[&str],
    ) -> Result<Option<AuthenticatedPassiveTelegram<'r, 'a>>, Error> {
        if authorization.len() != 1 {
            return Err(Error::Scope);
        }
        let observed = self.observe_current_tokens()?;
        let Some(index) = unique_match(&observed, authorization[0])? else {
            return Ok(None);
        };
        let entry = &self.entries[index];
        if method != "POST" || path != "/v1/messages" || entry.archive {
            return Err(Error::Scope);
        }
        let facts = observe_account(&self.store.connection, entry)?;
        let receipt = AuthenticatedPassiveTelegram {
            registry: self,
            index,
            digest: observed[index],
            facts,
        };
        receipt.recheck()?;
        Ok(Some(receipt))
    }
}

/// No Debug/serialization, raw token, public constructor, generic grants or
/// sender/route inference. Future actual sink must consume this same scope.
pub(crate) struct AuthenticatedPassiveTelegram<'r, 'a> {
    registry: &'r ConfiguredPassiveInboundRegistry<'a>,
    index: usize,
    digest: [u8; 32],
    facts: PassiveAccountFacts,
}
impl AuthenticatedPassiveTelegram<'_, '_> {
    pub(crate) fn recheck(&self) -> Result<(), Error> {
        let current = self.registry.observe_current_tokens()?;
        if unique_digest(&current, &self.digest)? != Some(self.index) {
            return Err(Error::Changed);
        }
        if observe_account(
            &self.registry.store.connection,
            &self.registry.entries[self.index],
        )? != self.facts
        {
            return Err(Error::Changed);
        }
        Ok(())
    }
    /// Reobserve this authenticated account on the actual primary stage's
    /// held writer, never an arbitrary store or generic owner bearer.
    pub(crate) fn checked_writer_scope(
        &self,
        store: &ReadStore,
        writer: &Connection,
    ) -> Result<(&str, &str), Error> {
        if !std::ptr::eq(self.registry.store, store) || writer.is_readonly("main")? {
            return Err(Error::Scope);
        }
        let query_only: bool = writer.query_row("PRAGMA query_only", [], |r| r.get(0))?;
        if query_only {
            return Err(Error::Scope);
        }
        self.recheck()?;
        if observe_account(writer, &self.registry.entries[self.index])? != self.facts {
            return Err(Error::Changed);
        }
        Ok((&self.facts.user, &self.facts.account))
    }
    pub(crate) fn scope(&self) -> Result<(&str, &str), Error> {
        self.recheck()?;
        Ok((&self.facts.user, &self.facts.account))
    }
}

#[cfg(test)]
#[path = "configured_telegram_inbound_source_tests.rs"]
mod tests;
