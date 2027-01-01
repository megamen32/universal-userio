//! Private selected-stage voice download. The durable job and its existing
//! sidecar claim, not caller data or HTTP authorization, select the exact
//! configured owner's Telegram account and canonical incoming voice row.
//! No scheduler/route, STT, queue settlement or production activation.
use super::{registry_entry, same_row, PublicAccountRow};
use crate::{
    configured_owner_principal::VerifiedConfiguredOwner,
    read_process_startup::trusted_composition::ActivatedPrimaryStage, ReadStore,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};
use userio_core::telegram_passive_projection::project_passive_incoming;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DownloadError {
    Scope,
    Storage,
    Custody,
    Unavailable,
    Refused,
    Malformed,
}
impl From<rusqlite::Error> for DownloadError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

#[derive(PartialEq)]
struct QueueRow {
    key: String,
    entry: String,
    payload: String,
    due: f64,
    attempts: i64,
}
fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<QueueRow> {
    Ok(QueueRow {
        key: r.get(0)?,
        entry: r.get(1)?,
        payload: r.get(2)?,
        due: r.get(3)?,
        attempts: r.get(4)?,
    })
}
fn current_row(db: &Connection, key: &str) -> Result<Option<QueueRow>, DownloadError> {
    Ok(db.query_row("SELECT retry_key,entry_json,payload_json,next_attempt,attempts FROM main.voice_transcription_retries WHERE retry_key=?1 COLLATE BINARY",[key],row).optional()?)
}
fn due(db: &Connection, user: &str, now: f64) -> Result<Option<QueueRow>, DownloadError> {
    let exists:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name='voice_transcription_retries' AND type='table')",[],|r|r.get(0))?;
    if !exists {
        return Ok(None);
    }
    let prefix = format!("{user}|");
    Ok(db.query_row("SELECT retry_key,entry_json,payload_json,next_attempt,attempts FROM main.voice_transcription_retries WHERE substr(retry_key,1,length(?1))=?1 COLLATE BINARY AND next_attempt<=?2 ORDER BY next_attempt,retry_key LIMIT 1",params![prefix,now],row).optional()?)
}
fn database_path(db: &Connection) -> Result<PathBuf, DownloadError> {
    let raw: String = db.query_row(
        "SELECT file FROM pragma_database_list WHERE name='main'",
        [],
        |r| r.get(0),
    )?;
    let path = PathBuf::from(raw);
    if !path.is_absolute() || fs::canonicalize(&path).map_err(|_| DownloadError::Custody)? != path {
        return Err(DownloadError::Custody);
    }
    Ok(path)
}
fn private_claim(
    reader: &Connection,
    writer: &Connection,
) -> Result<Option<(PathBuf, File)>, DownloadError> {
    let path = database_path(writer)?;
    if database_path(reader)? != path {
        return Err(DownloadError::Scope);
    }
    let uid = unsafe { libc::geteuid() };
    let gid = unsafe { libc::getegid() };
    let parent = fs::symlink_metadata(path.parent().ok_or(DownloadError::Custody)?)
        .map_err(|_| DownloadError::Custody)?;
    let db = fs::symlink_metadata(&path).map_err(|_| DownloadError::Custody)?;
    if !parent.is_dir()
        || parent.uid() != uid
        || parent.gid() != gid
        || parent.mode() & 0o7777 != 0o700
        || !db.is_file()
        || db.uid() != uid
        || db.gid() != gid
        || db.mode() & 0o7777 != 0o600
    {
        return Err(DownloadError::Custody);
    }
    let mut name = path
        .file_name()
        .ok_or(DownloadError::Custody)?
        .to_os_string();
    name.push(".voice-retry.lock");
    let lock_path = path.with_file_name(name);
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&lock_path)
        .map_err(|_| DownloadError::Custody)?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return if std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock {
            Ok(None)
        } else {
            Err(DownloadError::Custody)
        };
    }
    let claim = (lock_path, lock);
    check_lock(&claim.0, &claim.1)?;
    Ok(Some(claim))
}
fn check_lock(path: &Path, lock: &File) -> Result<(), DownloadError> {
    let fd = lock.metadata().map_err(|_| DownloadError::Custody)?;
    let name = fs::symlink_metadata(path).map_err(|_| DownloadError::Custody)?;
    if !fd.is_file()
        || !name.is_file()
        || fd.nlink() != 1
        || name.nlink() != 1
        || fd.uid() != unsafe { libc::geteuid() }
        || fd.gid() != unsafe { libc::getegid() }
        || fd.mode() & 0o7777 != 0o600
        || (fd.dev(), fd.ino()) != (name.dev(), name.ino())
    {
        return Err(DownloadError::Custody);
    }
    Ok(())
}
fn account_row(
    db: &Connection,
    user: &str,
    account: &str,
) -> Result<PublicAccountRow, DownloadError> {
    let mut stmt=db.prepare("SELECT id,provider,display_name,can_read,can_reply,enabled FROM main.provider_accounts WHERE user_id=?1 COLLATE BINARY AND id=?2 COLLATE BINARY LIMIT 2")?;
    let mut rows = stmt.query(params![user, account])?;
    let r = rows.next()?.ok_or(DownloadError::Scope)?;
    let (read, reply, enabled): (i64, i64, i64) = (r.get(3)?, r.get(4)?, r.get(5)?);
    let result = PublicAccountRow {
        id: r.get(0)?,
        provider: r.get(1)?,
        display_name: r.get(2)?,
        can_read: read == 1,
        can_reply: reply == 1,
        enabled: enabled == 1,
    };
    if rows.next()?.is_some()
        || result.id != account
        || result.provider != "telegram"
        || !result.enabled
        || !result.can_read
    {
        return Err(DownloadError::Scope);
    }
    Ok(result)
}

pub(super) struct ClaimedVoiceDownload {
    row: QueueRow,
    user: String,
    account: PublicAccountRow,
    peer: String,
    message: String,
    at: f64,
    handle: String,
    mime: String,
    lock_path: PathBuf,
    _lock: File,
}
impl ClaimedVoiceDownload {
    pub(super) fn account(&self) -> &str {
        &self.account.id
    }
    pub(super) fn handle(&self) -> &str {
        &self.handle
    }
    pub(super) fn mime(&self) -> &str {
        &self.mime
    }
    fn bound_row(&self, db: &Connection) -> Result<(), DownloadError> {
        if current_row(db, &self.row.key)?.as_ref() != Some(&self.row)
            || !same_row(
                &account_row(db, &self.user, &self.account.id)?,
                &self.account,
            )
        {
            return Err(DownloadError::Scope);
        }
        let count:i64=db.query_row("SELECT COUNT(*) FROM main.message_attachments WHERE user_id=?1 COLLATE BINARY AND source='telegram' COLLATE BINARY AND message_id=?2 COLLATE BINARY",params![self.user,self.message],|r|r.get(0))?;
        let mut stmt=db.prepare("SELECT m.body,m.received_at,a.kind,a.content_type,a.transcription_status,a.provider_ref,a.transcript FROM main.messages m JOIN main.conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id JOIN main.message_attachments a ON a.user_id=m.user_id AND a.source=m.source AND a.message_id=m.message_id WHERE m.user_id=?1 COLLATE BINARY AND m.source='telegram' COLLATE BINARY AND m.message_id=?2 COLLATE BINARY AND m.direction='incoming' AND m.deleted_at IS NULL AND m.edited_at IS NULL AND c.source='telegram' COLLATE BINARY AND c.route_id='telegram' COLLATE BINARY AND c.account_ref=?3 COLLATE BINARY AND c.peer_id=?4 COLLATE BINARY AND a.idx=0 LIMIT 2")?;
        let mut rows = stmt.query(params![self.user, self.message, self.account.id, self.peer])?;
        let r = rows.next()?.ok_or(DownloadError::Scope)?;
        let (body, at, kind, mime, status, raw, transcript): (
            String,
            f64,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = (
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(3)?,
            r.get(4)?,
            r.get(5)?,
            r.get(6)?,
        );
        if count != 1
            || rows.next()?.is_some()
            || body != "[Voice message]"
            || at != self.at
            || kind != "voice"
            || mime != self.mime
            || status.as_deref() != Some("retryable")
            || raw.as_deref().is_some_and(|v| v != self.handle)
            || transcript.is_some()
        {
            return Err(DownloadError::Scope);
        }
        Ok(())
    }
    pub(super) fn recheck(
        &self,
        store: &ReadStore,
        owner: &VerifiedConfiguredOwner<'_>,
        writer: &Connection,
    ) -> Result<(), DownloadError> {
        check_lock(&self.lock_path, &self._lock)?;
        let identity = owner
            .current_identity(store)
            .map_err(|_| DownloadError::Scope)?;
        if identity.user_id() != self.user
            || owner
                .observe_current_writer_identity(writer)
                .map_err(|_| DownloadError::Scope)?
                != *identity
            || !writer.is_autocommit()
        {
            return Err(DownloadError::Scope);
        }
        self.bound_row(&store.connection)?;
        self.bound_row(writer)
    }
}

// Only the already-activated retained-stage owner can select this job. The
// returned private receipt keeps the same legacy queue lock through the next
// caller-owned STT/settlement phase; it is not a completed queue claim.
// The session-host response echoes request_id, not account/peer/handle; the
// latter binding remains the locally rechecked selected request, not a
// stronger independent provider attestation.
pub(crate) struct BoundVoiceDownload {
    _claim: ClaimedVoiceDownload,
    bytes: Vec<u8>,
    mime: String,
}
impl BoundVoiceDownload {
    #[cfg(test)]
    pub(crate) fn fictional_observation(&self) -> (usize, &str) {
        (self.bytes.len(), &self.mime)
    }
}

pub(crate) fn download_due_voice_retry(
    primary: &mut ActivatedPrimaryStage,
    now: f64,
) -> Result<Option<BoundVoiceDownload>, DownloadError> {
    if !now.is_finite() || now <= 0.0 {
        return Err(DownloadError::Scope);
    }
    primary
        .with_connected_owner(|store, owner, writer| {
            let user = owner
                .current_identity(store)
                .map_err(|_| DownloadError::Scope)?
                .user_id()
                .to_owned();
            if user.contains('|') {
                return Err(DownloadError::Scope);
            }
            if due(writer, &user, now)?.is_none() {
                return Ok(None);
            }
            let Some((lock_path, lock)) = private_claim(&store.connection, writer)? else {
                return Ok(None);
            };
            let Some(row) = due(writer, &user, now)? else {
                return Ok(None);
            };
            let entry: Value =
                serde_json::from_str(&row.entry).map_err(|_| DownloadError::Malformed)?;
            let payload: Value =
                serde_json::from_str(&row.payload).map_err(|_| DownloadError::Malformed)?;
            let projected =
                project_passive_incoming(&payload, now).map_err(|_| DownloadError::Malformed)?;
            let voice = projected
                .voice_retry_payload
                .as_ref()
                .ok_or(DownloadError::Scope)?;
            let handle = voice["event"]["message"]["media"]["media_handle"]
                .as_str()
                .ok_or(DownloadError::Malformed)?
                .to_owned();
            let mime = voice["event"]["message"]["media"]["mime_type"]
                .as_str()
                .ok_or(DownloadError::Malformed)?
                .to_owned();
            if entry["user_id"].as_str() != Some(user.as_str())
                || entry["account_ref"].as_str() != Some(projected.account.as_str())
                || projected.account.contains('|')
                || row.key != format!("{user}|{}|{}", projected.account, projected.legacy_suffix)
                || !(0..8).contains(&row.attempts)
                || !row.due.is_finite()
                || row.due > now
            {
                return Err(DownloadError::Scope);
            }
            let claim = ClaimedVoiceDownload {
                row,
                user: user.clone(),
                account: account_row(&store.connection, &user, &projected.account)?,
                peer: projected.peer,
                message: projected.message_id,
                at: projected.received_at,
                handle,
                mime,
                lock_path,
                _lock: lock,
            };
            claim.recheck(store, owner, writer)?;
            let account = store
                .observe_configured_telegram_read_account(owner, &claim.account)
                .map_err(|_| DownloadError::Scope)?;
            let snapshot = registry_entry::select_registry_snapshot(registry_entry::LOCAL_ADAPTERS)
                .map_err(|_| DownloadError::Custody)?;
            let entry = account
                .retain_unique_registry_entry(&snapshot)
                .map_err(|_| DownloadError::Custody)?;
            let (bytes, mime) = entry.download_claimed_voice(&claim, writer)?;
            claim.recheck(store, owner, writer)?;
            Ok(Some(BoundVoiceDownload {
                _claim: claim,
                bytes,
                mime,
            }))
        })
        .map_err(|_| DownloadError::Custody)?
}
