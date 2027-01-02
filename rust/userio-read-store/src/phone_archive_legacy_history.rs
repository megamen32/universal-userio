//! Read-only compatibility for the actual historical SSH importer receipt.
//! The existing owner-gated writer transaction fences v1 claim creation;
//! exact live message/manifest/receipt and descriptor checks are retained.
//! No receipt upgrade, claim creation, raw download or new authority.
use super::*;
use crate::{
    conversation_identity::ConversationIdentity,
    phone_archive_receipt_decoder::validate_legacy_archive_receipt,
};
use rusqlite::TransactionState;

fn require_claim_fence(tx: &Transaction<'_>) -> Result<(), ArchiveReadError> {
    if tx.is_autocommit()
        || tx
            .transaction_state(Some("main"))
            .map_err(|_| ArchiveReadError)?
            != TransactionState::Write
    {
        return Err(ArchiveReadError);
    }
    Ok(())
}

fn claim_exists(tx: &Transaction<'_>, call: &str) -> Result<bool, ArchiveReadError> {
    tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.settings WHERE key=?1 COLLATE BINARY)",
        [format!("agentcall_archive_owner_v1:{call}")],
        |row| row.get(0),
    )
    .map_err(|_| ArchiveReadError)
}

/// Actual old importer emitted this canonical event. A merely similar old
/// local event or a missing receipt is not a trusted historical description.
fn old_target<'m>(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message: &'m Value,
) -> Result<(ConversationIdentity, &'m str, &'m str), ArchiveReadError> {
    require_claim_fence(tx)?;
    let (current, call, id) = current_phone_archive_message(tx, owner, conversation, message)?;
    if claim_exists(tx, call)?
        || id != format!("agentcall-archive-{call}")
        || message["direction"].as_str() != Some("system")
        || message["body"].as_str() != Some("Звонок завершён")
        || current.account_ref.is_empty()
        || current.peer_id.is_empty()
    {
        return Err(ArchiveReadError);
    }
    Ok((current, call, id))
}

fn observe_old_history(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    current: &ConversationIdentity,
    call: &str,
    id: &str,
    message: &Value,
    root: &File,
    host: &str,
) -> Result<Value, ArchiveReadError> {
    require_claim_fence(tx)?;
    if claim_exists(tx, call)? {
        return Err(ArchiveReadError);
    }
    let scope = OwnedAudioScope {
        owner: owner.user_id(),
        conversation_id: &current.id,
        source: &current.source,
        account_ref: &current.account_ref,
        peer_ref: &current.peer_id,
    };
    let folder = open_relative(root, call, true)?;
    let before = folder.metadata().map_err(|_| ArchiveReadError)?;
    let mut observed = Vec::new();
    let receipt_bytes = bounded_bytes(&folder, "reserve-source.json", 8192, &mut observed)?;
    validate_legacy_archive_receipt(&receipt_bytes, host).map_err(|_| ArchiveReadError)?;
    let archive = finish_phone_archive_observation(
        root, folder, before, observed, owner, scope, call, id, message,
    )?;
    // The audited write transaction has excluded competing durable claim
    // publication throughout the observation. Any observed claim is a hard
    // refusal, not a legacy fallback.
    require_claim_fence(tx)?;
    if claim_exists(tx, call)? {
        return Err(ArchiveReadError);
    }
    Ok(archive.metadata)
}

/// A named object, even a dangling symlink or a non-directory, is not
/// recording absence. Only ENOENT on the already selected directory fd
/// proves this fixed archive directory does not currently exist.
fn archive_directory_absent(root: &File, call: &str) -> Result<bool, ArchiveReadError> {
    if !canonical_call_id(call) {
        return Err(ArchiveReadError);
    }
    let name = CString::new(call).map_err(|_| ArchiveReadError)?;
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    let rc = unsafe {
        libc::fstatat(
            root.as_raw_fd(),
            name.as_ptr(),
            st.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc == 0 {
        return Ok(false);
    }
    if std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT) {
        return Ok(true);
    }
    Err(ArchiveReadError)
}

fn observe_unclaimed_history(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    current: &ConversationIdentity,
    call: &str,
    id: &str,
    message: &Value,
    root: &File,
    host: &str,
) -> Result<Option<Value>, ArchiveReadError> {
    require_claim_fence(tx)?;
    if claim_exists(tx, call)? {
        return Err(ArchiveReadError);
    }
    let before = root.metadata().map_err(|_| ArchiveReadError)?;
    if !before.is_dir() || before.mode() & 0o022 != 0 {
        return Err(ArchiveReadError);
    }
    let result = if archive_directory_absent(root, call)? {
        None
    } else {
        Some(observe_old_history(
            tx, owner, current, call, id, message, root, host,
        )?)
    };
    // A concurrent archive publication changes the opened directory, even
    // when it is an older SSH transfer with no durable v1 claim. A missing
    // receipt within an observed folder remains a refusal.
    let after = root.metadata().map_err(|_| ArchiveReadError)?;
    require_claim_fence(tx)?;
    if !identity(&before, &after) || claim_exists(tx, call)? {
        return Err(ArchiveReadError);
    }
    Ok(result)
}

#[cfg(test)]
fn read_unclaimed_history_from_root(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message: &Value,
    root: &File,
    host: &str,
) -> Result<Option<Value>, ArchiveReadError> {
    let (current, call, id) = old_target(tx, owner, conversation, message)?;
    observe_unclaimed_history(tx, owner, &current, call, id, message, root, host)
}

#[cfg(test)]
fn read_old_history_from_root(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message: &Value,
    root: &File,
    host: &str,
) -> Result<Value, ArchiveReadError> {
    read_unclaimed_history_from_root(tx, owner, conversation, message, root, host)?
        .ok_or(ArchiveReadError)
}

pub(crate) fn read_history_recording(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message: &Value,
) -> Result<Option<Value>, ArchiveReadError> {
    require_claim_fence(tx)?;
    let call = message["sender"]
        .as_str()
        .filter(|s| canonical_call_id(s))
        .ok_or(ArchiveReadError)?;
    // A present, even malformed or conflicting, claim only goes through
    // the existing strict v1 reader. It can never select historical mode.
    if claim_exists(tx, call)? {
        return read_v1_recording(tx, owner, conversation, message).map(Some);
    }
    let (current, call, id) = old_target(tx, owner, conversation, message)?;
    let host = match std::env::var_os("USERIO_ARCHIVE_RECORDING_HOST") {
        Some(value) => value.into_string().map_err(|_| ArchiveReadError)?,
        None => "server-44".to_owned(),
    };
    let root = legacy_root()?;
    let before = root.metadata().map_err(|_| ArchiveReadError)?;
    let result = observe_unclaimed_history(tx, owner, &current, call, id, message, &root, &host)?;
    let visible = legacy_root()?.metadata().map_err(|_| ArchiveReadError)?;
    if !identity(&before, &visible) {
        return Err(ArchiveReadError);
    }
    Ok(result)
}

#[cfg(test)]
#[path = "phone_archive_legacy_history_tests.rs"]
mod tests;
