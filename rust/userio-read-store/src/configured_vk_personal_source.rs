//! Actual selected personal VK read source. Exact retained owner/slot,
//! protected ConnectorSecrets record and provider-only dialogs/history.
//! Ordinary supported text history commits through the selected writer;
//! no provider mutation, ACK or active dispatch here.
use super::{
    configured_connected_poll_source::SelectedVkSlot,
    configured_connected_vault::{ProtectedVault, ROOT},
    VerifiedConfiguredOwner,
};
use crate::ReadStore;
use rusqlite::params;
use serde::Deserialize;
use serde_json::Value;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VkPollError {
    Scope,
    Changed,
    SourceUnavailable,
    ObservationFailed,
    Permission,
    RateLimited,
}
type Error = VkPollError;

#[derive(PartialEq)]
struct AccountRow {
    user: String,
    account: String,
    credential: String,
}
fn positive(raw: &str) -> bool {
    raw.parse::<u64>()
        .is_ok_and(|v| v > 0 && v.to_string() == raw)
}
fn selected_row(
    store: &ReadStore,
    owner: &VerifiedConfiguredOwner<'_>,
    slot: &SelectedVkSlot<'_, '_, '_>,
) -> Result<AccountRow, Error> {
    slot.recheck_scope(store, owner)
        .map_err(|_| Error::Changed)?;
    let facts = owner.current_identity(store).map_err(|_| Error::Changed)?;
    let account = slot.account_id();
    if !account.strip_prefix("vk:").is_some_and(positive) {
        return Err(Error::Scope);
    }
    let mut statement=store.connection.prepare("SELECT user_id,id,provider,credential_ref,enabled,can_read FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2").map_err(|_|Error::SourceUnavailable)?;
    let mut rows = statement
        .query(params![facts.user_id(), account])
        .map_err(|_| Error::SourceUnavailable)?;
    let row = rows
        .next()
        .map_err(|_| Error::SourceUnavailable)?
        .ok_or(Error::Scope)?;
    let (user, id, provider, credential, enabled, read): (
        String,
        String,
        String,
        String,
        i64,
        i64,
    ) = (
        row.get(0).map_err(|_| Error::Scope)?,
        row.get(1).map_err(|_| Error::Scope)?,
        row.get(2).map_err(|_| Error::Scope)?,
        row.get(3).map_err(|_| Error::Scope)?,
        row.get(4).map_err(|_| Error::Scope)?,
        row.get(5).map_err(|_| Error::Scope)?,
    );
    if rows.next().map_err(|_| Error::SourceUnavailable)?.is_some()
        || user != facts.user_id()
        || id != account
        || provider != "vk"
        || enabled != 1
        || read != 1
        || !credential.strip_prefix("connector:").is_some_and(|key| {
            (24..=64).contains(&key.len())
                && key
                    .bytes()
                    .all(|v| v.is_ascii_lowercase() || v.is_ascii_digit())
        })
    {
        return Err(Error::Scope);
    }
    Ok(AccountRow {
        user,
        account: id,
        credential,
    })
}
#[derive(Deserialize)]
struct VaultRecord {
    provider: String,
    kind: String,
    user_id: String,
    account_id: String,
    vk_user_id: String,
    access_token: String,
    expires_at: Option<String>,
}
impl VaultRecord {
    fn same(&self, other: &Self) -> bool {
        self.provider == other.provider
            && self.kind == other.kind
            && self.user_id == other.user_id
            && self.account_id == other.account_id
            && self.vk_user_id == other.vk_user_id
            && self.expires_at == other.expires_at
            && bool::from(
                self.access_token
                    .as_bytes()
                    .ct_eq(other.access_token.as_bytes()),
            )
    }
}
fn decode_record(bytes: &[u8], row: &AccountRow) -> Result<VaultRecord, Error> {
    let value: VaultRecord = serde_json::from_slice(bytes).map_err(|_| Error::Scope)?;
    if value.provider != "vk"
        || value.kind != "personal"
        || value.user_id != row.user
        || value.account_id != row.account
        || row.account.strip_prefix("vk:") != Some(value.vk_user_id.as_str())
        || !positive(&value.vk_user_id)
        || !(10..=4096).contains(&value.access_token.chars().count())
        || value.access_token.chars().any(|c| c.is_control())
    {
        return Err(Error::Scope);
    }
    Ok(value)
}
fn check_root() -> Result<(), Error> {
    if std::env::var_os("USERIO_CONNECTION_SECRETS_DIR")
        .is_some_and(|value| value.to_str() != Some(ROOT))
    {
        return Err(Error::SourceUnavailable);
    }
    Ok(())
}
fn cursor(db: &rusqlite::Connection, user: &str, key: &str) -> Result<Option<String>, Error> {
    let mut statement=db.prepare("SELECT value FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key=?2 COLLATE BINARY LIMIT 2").map_err(|_|Error::SourceUnavailable)?;
    let mut rows = statement
        .query(params![user, key])
        .map_err(|_| Error::SourceUnavailable)?;
    let Some(row) = rows.next().map_err(|_| Error::SourceUnavailable)? else {
        return Ok(None);
    };
    let value = row.get(0).map_err(|_| Error::Scope)?;
    if rows.next().map_err(|_| Error::SourceUnavailable)?.is_some() {
        return Err(Error::Scope);
    }
    Ok(Some(value))
}
fn position(raw: Option<&str>) -> Result<u64, Error> {
    let raw = raw.filter(|v| !v.is_empty()).unwrap_or("0");
    raw.parse::<u64>()
        .ok()
        .filter(|v| v.to_string() == raw)
        .ok_or(Error::Scope)
}
fn provider_result(value: Value) -> Result<Value, Error> {
    let object = value.as_object().ok_or(Error::ObservationFailed)?;
    if let Some(error) = object.get("error") {
        return Err(match error.get("error_code").and_then(Value::as_i64) {
            Some(5 | 7 | 15 | 20 | 27 | 28) => Error::Permission,
            Some(6 | 29) => Error::RateLimited,
            _ => Error::ObservationFailed,
        });
    }
    object
        .get("response")
        .cloned()
        .ok_or(Error::ObservationFailed)
}
fn peer_id(value: &Value) -> Result<i64, Error> {
    value
        .get("conversation")
        .and_then(|v| v.get("peer"))
        .and_then(|v| v.get("id"))
        .and_then(Value::as_i64)
        .filter(|v| *v != 0)
        .ok_or(Error::ObservationFailed)
}
fn dialog_rows(value: Value) -> Result<(Vec<Value>, Vec<Value>, u64), Error> {
    let object = value.as_object().ok_or(Error::ObservationFailed)?;
    let items = object
        .get("items")
        .and_then(Value::as_array)
        .ok_or(Error::ObservationFailed)?;
    if items.len() > 40 {
        return Err(Error::ObservationFailed);
    }
    let mut seen = std::collections::BTreeSet::new();
    for item in items {
        if !seen.insert(peer_id(item)?) {
            return Err(Error::ObservationFailed);
        }
    }
    let total = match object.get("count") {
        None | Some(Value::Null) => items.len() as u64,
        Some(v) => {
            let count = v.as_u64().ok_or(Error::ObservationFailed)?;
            if count == 0 {
                items.len() as u64
            } else {
                count
            }
        }
    };
    let profiles = match object.get("profiles") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => v.as_array().cloned().ok_or(Error::ObservationFailed)?,
    };
    Ok((items.clone(), profiles, total))
}

/// Private captured catalog. Exact original dialog cursor and all observed
/// dialog entries, not a row authorisation or writable cursor.
pub(crate) struct ObservedVkDialogPage {
    source: usize,
    user: String,
    account: String,
    prior: Option<String>,
    offset: u64,
    total: u64,
    items: Vec<Value>,
    profiles: Vec<Value>,
}
pub(crate) struct RetainedVkPersonal<'a, 'owner, 'store> {
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedVkSlot<'a, 'owner, 'store>,
    row: AccountRow,
    vault: ProtectedVault,
    record: VaultRecord,
    last_call: Option<Instant>,
}
impl<'a, 'owner, 'store> RetainedVkPersonal<'a, 'owner, 'store> {
    pub(crate) fn prepare(
        store: &'store ReadStore,
        owner: &'owner VerifiedConfiguredOwner<'store>,
        slot: SelectedVkSlot<'a, 'owner, 'store>,
    ) -> Result<Self, Error> {
        check_root()?;
        let row = selected_row(store, owner, &slot)?;
        let vault =
            ProtectedVault::select(&row.credential).map_err(|_| Error::SourceUnavailable)?;
        let record = vault
            .read_record(|bytes| {
                decode_record(bytes, &row)
                    .map_err(|_| super::configured_connected_vault::Error::Incompatible)
            })
            .map_err(|_| Error::SourceUnavailable)?;
        let source = Self {
            store,
            owner,
            slot,
            row,
            vault,
            record,
            last_call: None,
        };
        source.recheck()?;
        Ok(source)
    }
    fn recheck(&self) -> Result<(), Error> {
        check_root()?;
        if selected_row(self.store, self.owner, &self.slot)? != self.row {
            return Err(Error::Changed);
        }
        let current = self
            .vault
            .read_record(|bytes| {
                decode_record(bytes, &self.row)
                    .map_err(|_| super::configured_connected_vault::Error::Incompatible)
            })
            .map_err(|_| Error::Changed)?;
        if !self.record.same(&current) {
            return Err(Error::Changed);
        }
        Ok(())
    }
    fn dialog_key(&self) -> String {
        format!("vk-personal:dialog-page:{}", self.row.account)
    }
    fn peer_key(&self, peer: i64) -> String {
        format!("vk-personal:message-cursor:{}:{peer}", self.row.account)
    }
    fn gate(&mut self) -> Result<(), Error> {
        if let Some(last) = self.last_call {
            if let Some(wait) = Duration::from_millis(360).checked_sub(last.elapsed()) {
                std::thread::sleep(wait);
            }
        }
        // Never hold a SQLite writer transaction across a provider read or
        // budget wait. Recheck the retained source again after the wait.
        self.recheck()?;
        self.last_call = Some(Instant::now());
        Ok(())
    }
    pub(crate) fn observe_dialog_page(&mut self) -> Result<ObservedVkDialogPage, Error> {
        self.recheck()?;
        let key = self.dialog_key();
        let prior = cursor(&self.store.connection, &self.row.user, &key)?;
        let offset = position(prior.as_deref())?;
        self.gate()?;
        if cursor(&self.store.connection, &self.row.user, &key)? != prior {
            return Err(Error::Changed);
        }
        let response = provider_result(
            userio_provider_http::vk_history::read_conversations(
                &self.record.access_token,
                offset,
                40,
            )
            .map_err(|_| Error::ObservationFailed)?,
        )?;
        let (items, profiles, total) = dialog_rows(response)?;
        self.recheck()?;
        if cursor(&self.store.connection, &self.row.user, &key)? != prior {
            return Err(Error::Changed);
        }
        Ok(ObservedVkDialogPage {
            source: self as *const Self as usize,
            user: self.row.user.clone(),
            account: self.row.account.clone(),
            prior,
            offset,
            total,
            items,
            profiles,
        })
    }
    fn verify_page(&self, page: &ObservedVkDialogPage) -> Result<(), Error> {
        self.recheck()?;
        if page.source != self as *const Self as usize
            || page.user != self.row.user
            || page.account != self.row.account
            || cursor(&self.store.connection, &self.row.user, &self.dialog_key())? != page.prior
        {
            return Err(Error::Changed);
        }
        Ok(())
    }
    pub(crate) fn read_dialog_history(
        &mut self,
        page: &ObservedVkDialogPage,
        index: usize,
        offset: u64,
    ) -> Result<Vec<Value>, Error> {
        if offset > 160 || offset % 40 != 0 {
            return Err(Error::Scope);
        }
        self.verify_page(page)?;
        let peer = peer_id(page.items.get(index).ok_or(Error::Scope)?)?;
        let key = self.peer_key(peer);
        let prior = cursor(&self.store.connection, &self.row.user, &key)?;
        self.gate()?;
        self.verify_page(page)?;
        if cursor(&self.store.connection, &self.row.user, &key)? != prior {
            return Err(Error::Changed);
        }
        let response = provider_result(
            userio_provider_http::vk_history::read_history(
                &self.record.access_token,
                peer,
                40,
                offset,
            )
            .map_err(|_| Error::ObservationFailed)?,
        )?;
        let rows = response
            .get("items")
            .and_then(Value::as_array)
            .filter(|v| v.len() <= 40 && v.iter().all(Value::is_object))
            .ok_or(Error::ObservationFailed)?
            .clone();
        self.verify_page(page)?;
        if cursor(&self.store.connection, &self.row.user, &key)? != prior {
            return Err(Error::Changed);
        }
        Ok(rows)
    }
}

#[path = "configured_vk_personal_history.rs"]
mod history;
#[path = "configured_vk_personal_durable.rs"]
mod durable;
pub(crate) use durable::run_selected_vk_slot;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn exact_personal_vault_owner_account_and_dialog_peer_refusal() {
        let row = AccountRow {
            user: "fixture-owner".into(),
            account: "vk:123".into(),
            credential: format!("connector:{}", "a".repeat(32)),
        };
        let mut record = json!({"provider":"vk","kind":"personal","user_id":"fixture-owner","account_id":"vk:123","vk_user_id":"123","access_token":"synthetic-token"});
        assert!(decode_record(record.to_string().as_bytes(), &row).is_ok());
        record["vk_user_id"] = json!("124");
        assert!(decode_record(record.to_string().as_bytes(), &row).is_err());
        assert_eq!(
            provider_result(json!({"error":{"error_code":15}})),
            Err(Error::Permission)
        );
        assert_eq!(
            provider_result(json!({"error":{"error_code":29}})),
            Err(Error::RateLimited)
        );
        let item = json!({"conversation":{"peer":{"id":42,"type":"user"}}});
        assert_eq!(peer_id(&item), Ok(42));
        assert!(dialog_rows(json!({"items":[item.clone(),item]})).is_err());
        assert!(dialog_rows(json!({"items":[{"conversation":{"peer":{"id":0}}}]})).is_err());
    }
}
