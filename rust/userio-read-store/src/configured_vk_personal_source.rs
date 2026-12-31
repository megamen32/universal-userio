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

struct DialogScope {
    peer: i64,
    kind: &'static str,
    title: String,
    in_read: Option<u64>,
    latest: u64,
    prior_raw: Option<String>,
    previous: u64,
}
struct VkMedia {
    kind: &'static str,
    mime: &'static str,
    filename: String,
    size: Option<i64>,
    source: Option<String>,
    reference: String,
}
impl VkMedia {
    fn descriptor(&self) -> MaxIngressAttachment<'_> {
        MaxIngressAttachment {
            kind: self.kind,
            content_type: Some(self.mime),
            filename: Some(&self.filename),
            size: self.size,
            src: self.source.as_deref(),
            attachment_id: Some(&self.reference),
        }
    }
}
/// Finite, common exact Python mimetypes mappings. A document with an
/// unreviewed suffix is not advanced past with an invented MIME.
fn document_mime(name: &str) -> Result<&'static str, Error> {
    let Some((_, suffix)) = name.rsplit_once('.') else {
        return Ok("application/octet-stream");
    };
    match suffix.to_ascii_lowercase().as_str() {
        "pdf" => Ok("application/pdf"),
        "txt" => Ok("text/plain"),
        "jpg" | "jpeg" => Ok("image/jpeg"),
        "png" => Ok("image/png"),
        "gif" => Ok("image/gif"),
        "zip" => Ok("application/zip"),
        "doc" => Ok("application/msword"),
        "docx" => Ok("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        "xls" => Ok("application/vnd.ms-excel"),
        "xlsx" => Ok("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        _ => Err(Error::ObservationFailed),
    }
}
fn media_source(value: Option<&Value>) -> Result<Option<String>, Error> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(v)) if v.is_empty() => Ok(None),
        Some(Value::String(v)) if vk_native_media_url(v) => Ok(Some(v.clone())),
        _ => Err(Error::ObservationFailed),
    }
}
fn project_vk_attachment(attachment: &Value) -> Result<VkMedia, Error> {
    let kind = attachment
        .get("type")
        .and_then(Value::as_str)
        .ok_or(Error::ObservationFailed)?;
    if !matches!(kind, "photo" | "doc") {
        return Err(Error::ObservationFailed);
    }
    let value = attachment
        .get(kind)
        .filter(|v| v.is_object())
        .ok_or(Error::ObservationFailed)?;
    let owner = value
        .get("owner_id")
        .and_then(Value::as_i64)
        .ok_or(Error::ObservationFailed)?;
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .ok_or(Error::ObservationFailed)?;
    let mut reference = format!("{kind}{owner}_{id}");
    match value.get("access_key") {
        None | Some(Value::Null) => {}
        Some(Value::String(key)) if key.is_empty() => {}
        Some(Value::String(key))
            if key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) =>
        {
            reference.push('_');
            reference.push_str(key);
        }
        _ => return Err(Error::ObservationFailed),
    }
    if reference.len() > 256 {
        return Err(Error::ObservationFailed);
    }
    let size = match value.get("size") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_i64()
                .filter(|v| *v >= 0)
                .ok_or(Error::ObservationFailed)?,
        ),
    };
    let (kind, mime, filename, source) = if kind == "photo" {
        let mut best: Option<(u64, &Value)> = None;
        if let Some(sizes) = value.get("sizes").filter(|v| !v.is_null()) {
            for item in sizes.as_array().ok_or(Error::ObservationFailed)? {
                if !item.is_object()
                    || item
                        .get("url")
                        .is_none_or(|v| v.is_null() || v.as_str() == Some(""))
                {
                    continue;
                }
                let dimension = |k| -> Result<u64, Error> {
                    match item.get(k) {
                        None => Ok(0),
                        Some(v) => v.as_u64().ok_or(Error::ObservationFailed),
                    }
                };
                let area = dimension("width")?
                    .checked_mul(dimension("height")?)
                    .ok_or(Error::ObservationFailed)?;
                if best.is_none_or(|(old, _)| area > old) {
                    best = Some((area, item));
                }
            }
        }
        (
            "image",
            "image/jpeg",
            format!("photo-{id}.jpg"),
            media_source(best.and_then(|(_, v)| v.get("url")))?,
        )
    } else {
        let filename = match value.get("title") {
            None | Some(Value::Null) => format!("file-{id}"),
            Some(Value::String(v)) if v.is_empty() => format!("file-{id}"),
            Some(Value::String(v)) => v.clone(),
            _ => return Err(Error::ObservationFailed),
        };
        let mime = document_mime(&filename)?;
        ("doc", mime, filename, media_source(value.get("url"))?)
    };
    if filename.len() > 1024 || filename.chars().any(char::is_control) {
        return Err(Error::ObservationFailed);
    }
    Ok(VkMedia {
        kind,
        mime,
        filename,
        source,
        size,
        reference,
    })
}
struct TextRow {
    id: u64,
    sender: String,
    sender_name: String,
    body: String,
    received_at: f64,
    direction: &'static str,
    provider_read: Option<bool>,
    edited_at: Option<f64>,
    attachments: Vec<VkMedia>,
}
fn text_row(desc: &DialogScope, value: &Value) -> Result<TextRow, Error> {
    let id = value
        .get("id")
        .and_then(Value::as_u64)
        .filter(|v| *v > 0)
        .ok_or(Error::ObservationFailed)?;
    if value
        .get("peer_id")
        .is_some_and(|v| v.as_i64() != Some(desc.peer))
    {
        return Err(Error::Scope);
    }
    let attachments = match value.get("attachments") {
        None | Some(Value::Null) => Vec::new(),
        Some(v) => v
            .as_array()
            .ok_or(Error::ObservationFailed)?
            .iter()
            .map(project_vk_attachment)
            .collect::<Result<Vec<_>, _>>()?,
    };
    let text = match value.get("text") {
        None | Some(Value::Null) => "",
        Some(v) => v.as_str().ok_or(Error::ObservationFailed)?,
    };
    let body = if !text.is_empty() {
        text
    } else if !attachments.is_empty() {
        "[Вложение VK]"
    } else {
        return Err(Error::ObservationFailed);
    }
    .chars()
    .take(50_000)
    .collect();
    let received = value
        .get("date")
        .and_then(Value::as_u64)
        .filter(|v| (1..=9_007_199_254_740_991).contains(v))
        .ok_or(Error::ObservationFailed)?;
    let outgoing = match value.get("out") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(v) if v.as_u64() == Some(0) => false,
        Some(v) if v.as_u64() == Some(1) => true,
        _ => return Err(Error::ObservationFailed),
    };
    let from = value.get("from_id").and_then(Value::as_i64);
    if value
        .get("from_id")
        .is_some_and(|v| !v.is_null() && from.is_none())
        || from == Some(0)
    {
        return Err(Error::ObservationFailed);
    }
    let sender = from.unwrap_or(desc.peer).to_string();
    let sender_name = if from == Some(desc.peer) {
        desc.title.clone()
    } else {
        String::new()
    };
    let edited_at = match value.get("update_time") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let n = v
                .as_f64()
                .filter(|v| v.is_finite() && *v >= 0.)
                .ok_or(Error::ObservationFailed)?;
            (n != 0.).then_some(n)
        }
    };
    Ok(TextRow {
        id,
        sender,
        sender_name,
        body,
        received_at: received as f64,
        direction: if outgoing { "outgoing" } else { "incoming" },
        provider_read: if outgoing {
            None
        } else {
            desc.in_read.map(|r| id <= r)
        },
        edited_at,
        attachments,
    })
}
/// Exact legacy history cap/catch-up; prove ordered unique raw IDs, only
/// project eligible newer rows and refuse unsupported items before cursor.
fn assemble_history(
    desc: &DialogScope,
    mut read: impl FnMut(u64) -> Result<Vec<Value>, Error>,
) -> Result<(Vec<TextRow>, u64), Error> {
    let mut previous_id = None;
    let mut selected = Vec::new();
    let mut newest = None;
    for page_number in 0..5u64 {
        let page = read(page_number * 40)?;
        if page.len() > 40 {
            return Err(Error::ObservationFailed);
        }
        let mut reached = false;
        for value in &page {
            let id = value
                .get("id")
                .and_then(Value::as_u64)
                .filter(|v| *v > 0)
                .ok_or(Error::ObservationFailed)?;
            if previous_id.is_some_and(|v| v <= id) {
                return Err(Error::ObservationFailed);
            }
            previous_id = Some(id);
            if newest.is_none() {
                newest = Some(id);
            }
            if id <= desc.previous {
                reached = true;
                continue;
            }
            selected.push(text_row(desc, value)?);
        }
        if desc.previous == 0 || reached || page.len() < 40 {
            let candidate = newest
                .filter(|v| *v >= desc.latest && *v > desc.previous)
                .ok_or(Error::ObservationFailed)?;
            if selected.is_empty() {
                return Err(Error::ObservationFailed);
            }
            selected.reverse();
            return Ok((selected, candidate));
        }
    }
    // A full fifth page without the prior cursor is still an unproved gap.
    Err(Error::ObservationFailed)
}
impl RetainedVkPersonal<'_, '_, '_> {
    fn dialog_scope(
        &self,
        page: &ObservedVkDialogPage,
        index: usize,
    ) -> Result<DialogScope, Error> {
        self.verify_page(page)?;
        let item = page.items.get(index).ok_or(Error::Scope)?;
        let peer = peer_id(item)?;
        let conversation = item
            .get("conversation")
            .and_then(Value::as_object)
            .ok_or(Error::ObservationFailed)?;
        let peer_type = conversation
            .get("peer")
            .and_then(|v| v.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let kind = match peer_type {
            "chat" => "group",
            "user" | "group" => "direct",
            _ => {
                if peer >= 2_000_000_000 {
                    "group"
                } else {
                    "direct"
                }
            }
        };
        let latest = item
            .get("last_message")
            .and_then(|v| v.get("id"))
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .or_else(|| {
                conversation
                    .get("last_message_id")
                    .and_then(Value::as_u64)
                    .filter(|v| *v > 0)
            })
            .ok_or(Error::ObservationFailed)?;
        let in_read = match conversation.get("in_read") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_u64().ok_or(Error::ObservationFailed)?),
        };
        let chat_title = conversation
            .get("chat_settings")
            .and_then(|v| v.get("title"))
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty());
        let title = if let Some(title) = chat_title {
            title.to_owned()
        } else {
            let mut matching = page
                .profiles
                .iter()
                .filter(|p| p.get("id").and_then(Value::as_i64) == Some(peer));
            let name = matching.next().map(|p| {
                format!(
                    "{} {}",
                    p.get("first_name").and_then(Value::as_str).unwrap_or(""),
                    p.get("last_name").and_then(Value::as_str).unwrap_or("")
                )
                .trim()
                .chars()
                .take(120)
                .collect::<String>()
            });
            if matching.next().is_some() {
                return Err(Error::ObservationFailed);
            }
            name.unwrap_or_else(|| format!("VK {peer}"))
        };
        let prior_raw = cursor(&self.store.connection, &self.row.user, &self.peer_key(peer))?;
        let previous = position(prior_raw.as_deref())?;
        let scope = DialogScope {
            peer,
            kind,
            title,
            in_read,
            latest,
            prior_raw,
            previous,
        };
        self.verify_dialog_scope(
            &self.store.connection,
            &scope,
            scope.prior_raw.as_deref(),
            false,
        )?;
        Ok(scope)
    }
    /// Existing mismatched kinds require the separate legacy whole-chat
    /// workspace invalidation effect; never rotate past an unported update.
    fn verify_dialog_scope(
        &self,
        db: &rusqlite::Connection,
        desc: &DialogScope,
        expected: Option<&str>,
        require_room: bool,
    ) -> Result<(), Error> {
        if cursor(db, &self.row.user, &self.peer_key(desc.peer))?.as_deref() != expected {
            return Err(Error::Changed);
        }
        let key = format!("vk:{}:{}", self.row.account, desc.peer);
        let mut statement=db.prepare("SELECT source,account_ref,peer_id,conversation_kind,conversation_key FROM main.conversations WHERE user_id=?1 COLLATE BINARY AND ((source='vk' COLLATE BINARY AND account_ref=?2 COLLATE BINARY AND peer_id=?3 COLLATE BINARY) OR conversation_key=?4 COLLATE BINARY) LIMIT 2").map_err(|_|Error::SourceUnavailable)?;
        let mut rows = statement
            .query(params![
                self.row.user,
                self.row.account,
                desc.peer.to_string(),
                key
            ])
            .map_err(|_| Error::SourceUnavailable)?;
        if let Some(row) = rows.next().map_err(|_| Error::SourceUnavailable)? {
            let (source, account, peer, kind, actual_key): (
                String,
                String,
                String,
                String,
                String,
            ) = (
                row.get(0).map_err(|_| Error::Scope)?,
                row.get(1).map_err(|_| Error::Scope)?,
                row.get(2).map_err(|_| Error::Scope)?,
                row.get(3).map_err(|_| Error::Scope)?,
                row.get(4).map_err(|_| Error::Scope)?,
            );
            if rows.next().map_err(|_| Error::Scope)?.is_some()
                || source != "vk"
                || account != self.row.account
                || peer != desc.peer.to_string()
                || kind != desc.kind
                || actual_key != key
            {
                return Err(Error::Scope);
            }
        } else if require_room {
            return Err(Error::Changed);
        }
        Ok(())
    }
    fn observe_history(
        &mut self,
        page: &ObservedVkDialogPage,
        index: usize,
        desc: &DialogScope,
    ) -> Result<(Vec<TextRow>, u64), Error> {
        assemble_history(desc, |offset| {
            self.verify_dialog_scope(
                &self.store.connection,
                desc,
                desc.prior_raw.as_deref(),
                false,
            )?;
            let result = self.read_dialog_history(page, index, offset)?;
            self.verify_dialog_scope(
                &self.store.connection,
                desc,
                desc.prior_raw.as_deref(),
                false,
            )?;
            Ok(result)
        })
    }
}

use super::configured_connected_poll_source::{
    ConnectedSlotRunFailure, ConnectedSlotRunFailureReason as Failure, ConnectedSlotRunReceipt,
};
use super::configured_inbound_write::{
    page::{
        stage_complete_text_page, vk_native_media_url, CompleteTextIngressRow,
        MaxIngressAttachment, SelectedPageCursor,
    },
    InboundMessageRow, InboundWriteError, SelectedIngressAccount,
};
use rusqlite::{Connection, TransactionBehavior};

impl RetainedVkPersonal<'_, '_, '_> {
    fn verify_writer_account(&self, db: &Connection) -> Result<(), Error> {
        let mut statement=db.prepare("SELECT provider,credential_ref,enabled,can_read FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2").map_err(|_|Error::SourceUnavailable)?;
        let mut rows = statement
            .query(params![self.row.user, self.row.account])
            .map_err(|_| Error::SourceUnavailable)?;
        let row = rows
            .next()
            .map_err(|_| Error::SourceUnavailable)?
            .ok_or(Error::Changed)?;
        let (provider, credential, enabled, read): (String, String, i64, i64) = (
            row.get(0).map_err(|_| Error::Changed)?,
            row.get(1).map_err(|_| Error::Changed)?,
            row.get(2).map_err(|_| Error::Changed)?,
            row.get(3).map_err(|_| Error::Changed)?,
        );
        if rows.next().map_err(|_| Error::Changed)?.is_some()
            || provider != "vk"
            || credential != self.row.credential
            || enabled != 1
            || read != 1
        {
            return Err(Error::Changed);
        }
        Ok(())
    }
}
fn failure_reason(error: Error) -> Failure {
    match error {
        Error::Changed => Failure::CustodyChanged,
        Error::Scope => Failure::UnsupportedObservation,
        Error::SourceUnavailable => Failure::SourceUnavailable,
        _ => Failure::ObservationFailed,
    }
}
fn dialog_cursor_state(
    db: &Connection,
    user: &str,
    key: &str,
) -> Result<Option<(String, f64)>, Error> {
    let mut statement=db.prepare("SELECT value,updated_at FROM main.user_preferences WHERE user_id=?1 COLLATE BINARY AND key=?2 COLLATE BINARY LIMIT 2").map_err(|_|Error::SourceUnavailable)?;
    let mut rows = statement
        .query(params![user, key])
        .map_err(|_| Error::SourceUnavailable)?;
    let Some(row) = rows.next().map_err(|_| Error::SourceUnavailable)? else {
        return Ok(None);
    };
    let value: (String, f64) = (
        row.get(0).map_err(|_| Error::Scope)?,
        row.get(1).map_err(|_| Error::Scope)?,
    );
    if !value.1.is_finite() || rows.next().map_err(|_| Error::Scope)?.is_some() {
        return Err(Error::Scope);
    }
    Ok(Some(value))
}
fn rotate_dialog_cursor(
    source: &RetainedVkPersonal<'_, '_, '_>,
    page: &ObservedVkDialogPage,
    completed: &[(DialogScope, Option<String>, bool)],
    next: u64,
    writer: &mut Connection,
) -> Result<bool, Failure> {
    let value = next.to_string();
    let key = source.dialog_key();
    let selected = source
        .owner
        .current_identity(source.store)
        .map_err(|_| Failure::CustodyChanged)?;
    source.verify_page(page).map_err(failure_reason)?;
    let tx = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| Failure::IngressUnavailable)?;
    if source
        .owner
        .observe_current_writer_identity(&tx)
        .map_err(|_| Failure::CustodyChanged)?
        != *selected
    {
        return Err(Failure::CustodyChanged);
    }
    source.verify_writer_account(&tx).map_err(failure_reason)?;
    for (desc, expected, require_room) in completed {
        source
            .verify_dialog_scope(&tx, desc, expected.as_deref(), *require_room)
            .map_err(failure_reason)?;
        source
            .verify_dialog_scope(
                &source.store.connection,
                desc,
                expected.as_deref(),
                *require_room,
            )
            .map_err(failure_reason)?;
    }
    let before = dialog_cursor_state(&tx, &page.user, &key).map_err(failure_reason)?;
    if before.as_ref().map(|v| v.0.as_str()) != page.prior.as_deref() {
        return Err(Failure::CustodyChanged);
    }
    let changed = before.as_ref().map(|v| v.0.as_str()) != Some(value.as_str());
    let expected_at = if changed {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Failure::IngressUnavailable)?
            .as_secs_f64();
        let count=match before {
            Some((ref raw,at))=>{
                tx.execute("UPDATE main.user_preferences SET value=?1,updated_at=?2 WHERE user_id=?3 COLLATE BINARY AND key=?4 COLLATE BINARY AND value=?5 COLLATE BINARY AND updated_at=?6",params![value,now,page.user,key,raw,at])
            }
            None=>tx.execute("INSERT INTO main.user_preferences(user_id,key,value,updated_at) VALUES(?1,?2,?3,?4)",params![page.user,key,value,now]),
        }.map_err(|_|Failure::IngressUnavailable)?;
        if count != 1 {
            return Err(Failure::CustodyChanged);
        }
        now
    } else {
        before.ok_or(Failure::CustodyChanged)?.1
    };
    let expected = Some((value, expected_at));
    if dialog_cursor_state(&tx, &page.user, &key).map_err(failure_reason)? != expected {
        return Err(Failure::CommitOrReadbackFailed);
    }
    source.verify_page(page).map_err(failure_reason)?;
    tx.commit().map_err(|_| Failure::CommitOrReadbackFailed)?;
    source
        .recheck()
        .map_err(|_| Failure::CommitOrReadbackFailed)?;
    let writer_read = writer
        .unchecked_transaction()
        .map_err(|_| Failure::CommitOrReadbackFailed)?;
    let reader_read = source
        .store
        .connection
        .unchecked_transaction()
        .map_err(|_| Failure::CommitOrReadbackFailed)?;
    if source
        .owner
        .observe_current_writer_identity(&writer_read)
        .map_err(|_| Failure::CommitOrReadbackFailed)?
        != *selected
    {
        return Err(Failure::CommitOrReadbackFailed);
    }
    for db in [&*writer_read, &*reader_read] {
        source
            .verify_writer_account(db)
            .map_err(|_| Failure::CommitOrReadbackFailed)?;
        if dialog_cursor_state(db, &page.user, &key).map_err(|_| Failure::CommitOrReadbackFailed)?
            != expected
        {
            return Err(Failure::CommitOrReadbackFailed);
        }
        for (desc, expected, require_room) in completed {
            source
                .verify_dialog_scope(db, desc, expected.as_deref(), *require_room)
                .map_err(|_| Failure::CommitOrReadbackFailed)?;
        }
    }
    reader_read
        .rollback()
        .map_err(|_| Failure::CommitOrReadbackFailed)?;
    writer_read
        .rollback()
        .map_err(|_| Failure::CommitOrReadbackFailed)?;
    source
        .recheck()
        .map_err(|_| Failure::CommitOrReadbackFailed)?;
    Ok(changed)
}

/// Actual selected connected personal slot: at most five changed dialogs,
/// complete bounded catch-up per peer and durable rows/cursor before rotation.
/// No hold of the writer transaction during provider reads or rate waits.
pub(crate) fn run_selected_vk_slot<'a, 'owner, 'store>(
    store: &'store ReadStore,
    owner: &'owner VerifiedConfiguredOwner<'store>,
    slot: SelectedVkSlot<'a, 'owner, 'store>,
    writer: &mut Connection,
) -> Result<ConnectedSlotRunReceipt, ConnectedSlotRunFailure> {
    let mut verified = ConnectedSlotRunReceipt::default();
    let mut source = RetainedVkPersonal::prepare(store, owner, slot)
        .map_err(|e| verified.failure(failure_reason(e)))?;
    let selected = owner
        .current_identity(store)
        .map_err(|_| verified.failure(Failure::CustodyChanged))?;
    if owner
        .observe_current_writer_identity(writer)
        .map_err(|_| verified.failure(Failure::CustodyChanged))?
        != *selected
    {
        return Err(verified.failure(Failure::CustodyChanged));
    }
    source
        .verify_writer_account(writer)
        .map_err(|e| verified.failure(failure_reason(e)))?;
    let page = source
        .observe_dialog_page()
        .map_err(|e| verified.failure(failure_reason(e)))?;
    let mut completed = Vec::new();
    let mut processed = 0;
    let mut next_offset = page
        .offset
        .checked_add(page.items.len() as u64)
        .ok_or_else(|| verified.failure(Failure::UnsupportedObservation))?;
    for index in 0..page.items.len() {
        let desc = source
            .dialog_scope(&page, index)
            .map_err(|e| verified.failure(failure_reason(e)))?;
        if desc.latest <= desc.previous {
            let expected = desc.prior_raw.clone();
            let require_room = desc.previous > 0;
            completed.push((desc, expected, require_room));
            continue;
        }
        if processed >= 5 {
            next_offset = page
                .offset
                .checked_add(index as u64)
                .ok_or_else(|| verified.failure(Failure::UnsupportedObservation))?;
            break;
        }
        let (rows, candidate) = source
            .observe_history(&page, index, &desc)
            .map_err(|e| verified.failure(failure_reason(e)))?;
        let peer = desc.peer.to_string();
        let ids: Vec<_> = rows
            .iter()
            .map(|row| format!("{}|{}:{}", source.row.account, peer, row.id))
            .collect();
        let descriptors: Vec<Vec<_>> = rows
            .iter()
            .map(|row| row.attachments.iter().map(VkMedia::descriptor).collect())
            .collect();
        let rows: Vec<_> = rows
            .iter()
            .zip(&ids)
            .zip(&descriptors)
            .map(|((row, id), attachments)| CompleteTextIngressRow {
                message: InboundMessageRow {
                    message_id: id,
                    peer_id: &peer,
                    sender: &row.sender,
                    body: &row.body,
                    direction: row.direction,
                    received_at: row.received_at,
                    sender_is_bot: false,
                    edited_at: row.edited_at,
                    provider_read: row.provider_read,
                    provider_reply_to: "",
                    provider_thread_id: "",
                    reconciliation: desc.previous == 0,
                    attachments_present: !attachments.is_empty(),
                },
                sender_name: &row.sender_name,
                conversation_title: &desc.title,
                conversation_kind: desc.kind,
                attachments,
            })
            .collect();
        let account = SelectedIngressAccount::Vk {
            account_ref: &source.row.account,
            credential_ref: &source.row.credential,
            peer_id: &peer,
        };
        let mut tx = writer
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
        let staged = stage_complete_text_page(
            &mut tx,
            store,
            owner,
            account,
            &rows,
            SelectedPageCursor::Vk {
                prior: desc.prior_raw.as_deref(),
                candidate,
            },
            |db| {
                source
                    .verify_page(&page)
                    .map_err(|_| InboundWriteError::Scope)?;
                source
                    .verify_dialog_scope(db, &desc, desc.prior_raw.as_deref(), true)
                    .map_err(|_| InboundWriteError::Scope)?;
                source
                    .verify_dialog_scope(&store.connection, &desc, desc.prior_raw.as_deref(), false)
                    .map_err(|_| InboundWriteError::Scope)?;
                Ok(())
            },
        );
        let staged = match staged {
            Ok(staged) => staged,
            Err(error) => {
                tx.rollback()
                    .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
                return Err(verified.failure(match error {
                    InboundWriteError::Scope => Failure::CustodyChanged,
                    InboundWriteError::Unsupported => Failure::UnsupportedObservation,
                    _ => Failure::IngressUnavailable,
                }));
            }
        };
        tx.commit()
            .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
        let candidate = candidate.to_string();
        let durable = staged
            .verify_committed(writer, store, owner, account, |db| {
                source
                    .verify_page(&page)
                    .map_err(|_| InboundWriteError::Readback)?;
                source
                    .verify_dialog_scope(db, &desc, Some(&candidate), true)
                    .map_err(|_| InboundWriteError::Readback)
            })
            .map_err(|_| verified.failure(Failure::CommitOrReadbackFailed))?;
        verified.record_durable(durable);
        drop(rows);
        drop(ids);
        completed.push((desc, Some(candidate), true));
        processed += 1;
    }
    if page.items.is_empty() || next_offset >= page.total {
        next_offset = 0;
    }
    let changed = rotate_dialog_cursor(&source, &page, &completed, next_offset, writer)
        .map_err(|reason| verified.failure(reason))?;
    verified.cursor_changes += usize::from(changed);
    if page.items.is_empty() {
        verified.empty_pages += 1;
    }
    Ok(verified)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn actual_bounded_vk_history_text_cursor_and_gap_refusal() {
        let desc = DialogScope {
            peer: 111,
            kind: "direct",
            title: "Fictional Peer".into(),
            in_read: Some(11),
            latest: 12,
            prior_raw: Some("10".into()),
            previous: 10,
        };
        let row = |id: i64| json!({"id":id,"date":1000+id,"peer_id":111,"from_id":111,"out":0,"text":"  fictional  "});
        let (rows, candidate) = assemble_history(&desc, |offset| {
            assert_eq!(offset, 0);
            Ok(vec![row(12), row(11), row(10)])
        })
        .unwrap();
        assert_eq!(candidate, 12);
        assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), [11, 12]);
        assert_eq!(rows[0].body, "  fictional  ");
        assert_eq!(rows[0].provider_read, Some(true));
        let mut bad = row(12);
        bad["attachments"] = json!([{"type":"photo"}]);
        assert!(assemble_history(&desc, |_| Ok(vec![bad.clone(), row(10)])).is_err());
        let gap = DialogScope {
            latest: 500,
            ..desc
        };
        assert!(assemble_history(&gap, |offset| Ok((461 - offset as i64
            ..=500 - offset as i64)
            .rev()
            .map(row)
            .collect()))
        .is_err());
    }

    #[test]
    fn actual_vk_photo_doc_metadata_and_unsupported_refusal() {
        let photo = json!({"type":"photo","photo":{"owner_id":-7,"id":2,"access_key":"synthetic_key","sizes":[{"width":10,"height":10,"url":"https://fixture.userapi.com/small.jpg"},{"width":20,"height":20,"url":"https://fixture.userapi.com/large.jpg"}]}});
        let projected = project_vk_attachment(&photo).unwrap();
        assert_eq!(projected.reference, "photo-7_2_synthetic_key");
        assert_eq!(projected.filename, "photo-2.jpg");
        assert_eq!(
            projected.source.as_deref(),
            Some("https://fixture.userapi.com/large.jpg")
        );
        let doc = json!({"type":"doc","doc":{"owner_id":111,"id":3,"title":"fixture.pdf","url":"https://fixture.vk.com/file.pdf","size":123}});
        let projected = project_vk_attachment(&doc).unwrap();
        assert_eq!(projected.reference, "doc111_3");
        assert_eq!(projected.mime, "application/pdf");
        assert_eq!(projected.size, Some(123));
        let mut foreign = doc.clone();
        foreign["doc"]["url"] = json!("https://fixture.vk.com@foreign.invalid/file.pdf");
        assert!(project_vk_attachment(&foreign).is_err());
        assert!(project_vk_attachment(&json!({"type":"video"})).is_err());
        let desc = DialogScope {
            peer: 111,
            kind: "direct",
            title: String::new(),
            in_read: None,
            latest: 21,
            prior_raw: None,
            previous: 0,
        };
        let row = text_row(
            &desc,
            &json!({"id":21,"date":1001,"from_id":111,"text":"","attachments":[photo,doc]}),
        )
        .unwrap();
        assert_eq!(row.body, "[Вложение VK]");
        assert_eq!(row.attachments.len(), 2);
    }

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
