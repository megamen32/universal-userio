//! Actual read-only phone archive observations. V1 uses the existing durable
//! global claim and exact live owner/message coordinates held in an immediate tx.
//! No legacy receipt upgrade, raw PCM output, provider or arbitrary path.
use crate::{
    call_audio_projection::{project_verified_call_audio, OwnedAudioScope, VerifiedAudioMetadata},
    conversation_identity::lookup_conversation_identity,
    phone_archive_claim_decoder::decode_phone_archive_claim,
    phone_archive_manifest::{canonical_call_id, phone_manifest_facts},
    phone_archive_receipt::{correlate_phone_archive_receipt, DurableArchiveClaimFacts},
    phone_archive_receipt_decoder::decode_phone_archive_receipt,
    AdmittedOwner,
};
use rusqlite::{params, Transaction};
use serde_json::{json, Value};
use std::{
    ffi::CString,
    fs::{File, Metadata},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
};

#[derive(Debug)]
pub(crate) struct ArchiveReadError;
fn open_relative(dir: &File, name: &str, directory: bool) -> Result<File, ArchiveReadError> {
    // Only fixed leaf names or the already validated canonical UUID.
    if name.is_empty() || name.contains('/') || matches!(name, "." | "..") {
        return Err(ArchiveReadError);
    }
    let name = CString::new(name).map_err(|_| ArchiveReadError)?;
    let flags = libc::O_RDONLY
        | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | libc::O_CLOEXEC
        | if directory { libc::O_DIRECTORY } else { 0 };
    // SAFETY: held directory file descriptor and NUL-terminated leaf name;
    // successful open returns a new descriptor owned by File.
    let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(ArchiveReadError);
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let meta = file.metadata().map_err(|_| ArchiveReadError)?;
    if (directory && !meta.is_dir())
        || (!directory && (!meta.is_file() || meta.nlink() != 1))
        || meta.mode() & 0o022 != 0
    {
        return Err(ArchiveReadError);
    }
    Ok(file)
}
fn identity(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev()
        && a.ino() == b.ino()
        && a.mode() == b.mode()
        && a.uid() == b.uid()
        && a.gid() == b.gid()
        && a.nlink() == b.nlink()
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}
fn recheck(
    dir: &File,
    name: &str,
    file: &File,
    before: &Metadata,
    directory: bool,
) -> Result<(), ArchiveReadError> {
    let named = open_relative(dir, name, directory)?;
    let current = file.metadata().map_err(|_| ArchiveReadError)?;
    let visible = named.metadata().map_err(|_| ArchiveReadError)?;
    if !identity(before, &current) || !identity(&current, &visible) {
        return Err(ArchiveReadError);
    }
    Ok(())
}
type ObservedFile = (String, File, Metadata);
fn bounded_bytes(
    dir: &File,
    name: &str,
    max: u64,
    observed: &mut Vec<ObservedFile>,
) -> Result<Vec<u8>, ArchiveReadError> {
    let mut file = open_relative(dir, name, false)?;
    let before = file.metadata().map_err(|_| ArchiveReadError)?;
    if before.len() > max {
        return Err(ArchiveReadError);
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ArchiveReadError)?;
    if bytes.len() as u64 != before.len() {
        return Err(ArchiveReadError);
    }
    recheck(dir, name, &file, &before, false)?;
    observed.push((name.to_owned(), file, before));
    Ok(bytes)
}
fn optional_json(
    dir: &File,
    name: &str,
    observed: &mut Vec<ObservedFile>,
) -> Result<Option<Value>, ArchiveReadError> {
    // Distinguish true absence from denied/malformed files; no symlink
    // resolution or silent downgrade after a named object is observed.
    let path = CString::new(name).map_err(|_| ArchiveReadError)?;
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    let rc = unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            path.as_ptr(),
            st.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc != 0 {
        if std::io::Error::last_os_error().kind() == std::io::ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(ArchiveReadError);
    }
    let bytes = bounded_bytes(dir, name, 131072, observed)?;
    Ok(Some(
        serde_json::from_slice(&bytes).map_err(|_| ArchiveReadError)?,
    ))
}
fn track_frames(
    dir: &File,
    name: &str,
    rate: u32,
    observed: &mut Vec<ObservedFile>,
) -> Result<u64, ArchiveReadError> {
    let mut file = open_relative(dir, name, false)?;
    let before = file.metadata().map_err(|_| ArchiveReadError)?;
    if !(44..=44 + u64::from(rate) * 2 * 7200).contains(&before.len()) {
        return Err(ArchiveReadError);
    }
    let mut header = [0u8; 44];
    file.read_exact(&mut header).map_err(|_| ArchiveReadError)?;
    let result = userio_core::command::execute_pure(
        &json!({"version":1,"request_id":"archive-header","operation":"archive.decode_wav_header","input":{"header":header.to_vec(),"initial_file_bytes":before.len(),"manifest_rate":rate}}),
    );
    if result["ok"] != true || result["result"]["valid"] != true {
        return Err(ArchiveReadError);
    }
    let frames = result["result"]["frames"]
        .as_u64()
        .ok_or(ArchiveReadError)?;
    if frames.checked_mul(2).and_then(|n| n.checked_add(44)) != Some(before.len()) {
        return Err(ArchiveReadError);
    }
    recheck(dir, name, &file, &before, false)?;
    observed.push((name.to_owned(), file, before));
    Ok(frames)
}
fn legacy_root() -> Result<File, ArchiveReadError> {
    // Existing call_audio.ARCHIVE path, no request/env root override.
    let mut directory = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open("/")
        .map_err(|_| ArchiveReadError)?;
    for part in ["var", "lib", "agentcall", "recordings"] {
        directory = open_relative(&directory, part, true)?;
    }
    Ok(directory)
}
fn observe_v1_recording(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message: &Value,
) -> Result<(File, ObservedArchive), ArchiveReadError> {
    // Before even opening the fixed root, prove this is the current
    // selected v1 call shape and exact owner claim (legacy no-claim is not
    // a reason to probe arbitrary archive directories).
    let call = message["sender"]
        .as_str()
        .filter(|s| canonical_call_id(s))
        .ok_or(ArchiveReadError)?;
    if message["message_id"].as_str() != Some(format!("agentcall-archive-{call}").as_str()) {
        return Err(ArchiveReadError);
    }
    let current = lookup_conversation_identity(tx, owner, conversation)
        .map_err(|_| ArchiveReadError)?
        .ok_or(ArchiveReadError)?;
    let scope = OwnedAudioScope {
        owner: owner.user_id(),
        conversation_id: &current.id,
        source: &current.source,
        account_ref: &current.account_ref,
        peer_ref: &current.peer_id,
    };
    let raw: String = tx
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [format!("agentcall_archive_owner_v1:{call}")],
            |row| row.get(0),
        )
        .map_err(|_| ArchiveReadError)?;
    let _ = decode_phone_archive_claim(owner, scope, call, raw.as_bytes())
        .map_err(|_| ArchiveReadError)?;
    let host = match std::env::var_os("USERIO_ARCHIVE_RECORDING_HOST") {
        Some(value) => value.into_string().map_err(|_| ArchiveReadError)?,
        None => "server-44".to_owned(),
    };
    let root = legacy_root()?;
    let before = root.metadata().map_err(|_| ArchiveReadError)?;
    let result = observe_v1_from_root(tx, owner, conversation, message, &root, &host)?;
    let current = legacy_root()?.metadata().map_err(|_| ArchiveReadError)?;
    if !identity(&before, &current) {
        return Err(ArchiveReadError);
    }
    Ok((root, result))
}
pub(crate) fn read_v1_recording(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message: &Value,
) -> Result<Value, ArchiveReadError> {
    Ok(observe_v1_recording(tx, owner, conversation, message)?
        .1
        .metadata)
}
struct ObservedArchive {
    metadata: Value,
    call: String,
    folder: File,
    folder_before: Metadata,
    files: Vec<ObservedFile>,
}
#[cfg(test)]
fn read_v1_from_root(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message: &Value,
    root: &File,
    host: &str,
) -> Result<Value, ArchiveReadError> {
    Ok(observe_v1_from_root(tx, owner, conversation, message, root, host)?.metadata)
}
fn current_phone_archive_message<'m>(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message: &'m Value,
) -> Result<
    (
        crate::conversation_identity::ConversationIdentity,
        &'m str,
        &'m str,
    ),
    ArchiveReadError,
> {
    if tx.is_autocommit() {
        return Err(ArchiveReadError);
    }
    let current = lookup_conversation_identity(tx, owner, conversation)
        .map_err(|_| ArchiveReadError)?
        .ok_or(ArchiveReadError)?;
    let call = message["sender"]
        .as_str()
        .filter(|s| canonical_call_id(s))
        .ok_or(ArchiveReadError)?;
    let id = message["message_id"].as_str().ok_or(ArchiveReadError)?;
    let live=tx.query_row("SELECT sender,body,direction,received_at FROM messages WHERE user_id=?1 AND conversation_id=?2 AND source='phone' AND message_id=?3 AND deleted_at IS NULL",params![owner.user_id(),current.id,id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,f64>(3)?))).map_err(|_|ArchiveReadError)?;
    if current.source != "phone"
        || message["source"].as_str() != Some(current.source.as_str())
        || live.0 != call
        || message["body"].as_str() != Some(live.1.as_str())
        || message["direction"].as_str() != Some(live.2.as_str())
        || message["received_at"].as_f64() != Some(live.3)
    {
        return Err(ArchiveReadError);
    }
    Ok((current, call, id))
}

fn observe_v1_from_root(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message: &Value,
    root: &File,
    host: &str,
) -> Result<ObservedArchive, ArchiveReadError> {
    let (current, call, id) = current_phone_archive_message(tx, owner, conversation, message)?;
    let scope = OwnedAudioScope {
        owner: owner.user_id(),
        conversation_id: &current.id,
        source: &current.source,
        account_ref: &current.account_ref,
        peer_ref: &current.peer_id,
    };
    let raw: String = tx
        .query_row(
            "SELECT value FROM settings WHERE key=?1",
            [format!("agentcall_archive_owner_v1:{call}")],
            |row| row.get(0),
        )
        .map_err(|_| ArchiveReadError)?;
    let decoded = decode_phone_archive_claim(owner, scope, call, raw.as_bytes())
        .map_err(|_| ArchiveReadError)?;
    let claim = DurableArchiveClaimFacts {
        schema: &decoded.schema,
        owner: &decoded.owner,
        account_ref: &decoded.account_ref,
        peer_ref: &decoded.peer_ref,
        call_id: &decoded.call_id,
        fingerprint: &decoded.fingerprint,
    };
    let folder = open_relative(root, call, true)?;
    let before = folder.metadata().map_err(|_| ArchiveReadError)?;
    let mut observed = Vec::new();
    let receipt = decode_phone_archive_receipt(&bounded_bytes(
        &folder,
        "reserve-source.json",
        8192,
        &mut observed,
    )?)
    .map_err(|_| ArchiveReadError)?;
    correlate_phone_archive_receipt(
        owner,
        scope,
        call,
        message,
        host,
        Some(&claim),
        Some(&receipt.facts()),
    )
    .map_err(|_| ArchiveReadError)?;
    finish_phone_archive_observation(
        root, folder, before, observed, owner, scope, call, id, message,
    )
}

fn finish_phone_archive_observation(
    root: &File,
    folder: File,
    before: Metadata,
    mut observed: Vec<ObservedFile>,
    owner: &AdmittedOwner<'_>,
    scope: OwnedAudioScope<'_>,
    call: &str,
    id: &str,
    message: &Value,
) -> Result<ObservedArchive, ArchiveReadError> {
    let manifest = phone_manifest_facts(
        owner,
        scope,
        call,
        &bounded_bytes(&folder, "manifest.json", 65536, &mut observed)?,
    )
    .map_err(|_| ArchiveReadError)?;
    let mut transcript =
        optional_json(&folder, "live-transcript.json", &mut observed)?.unwrap_or_else(|| json!({}));
    if !transcript.is_object() {
        transcript = json!({});
    }
    if let Some(final_doc) = optional_json(&folder, "transcript.json", &mut observed)? {
        if final_doc["callId"].as_str() == Some(call) && final_doc["tracks"].is_object() {
            for name in ["caller", "assistant"] {
                let text = final_doc["tracks"][name]["segments"]
                    .as_array()
                    .map(|segments| {
                        segments
                            .iter()
                            .filter_map(|s| s["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default();
                if !text.is_empty() {
                    transcript[name] = json!(text);
                }
            }
        }
    }
    let caller = track_frames(&folder, "caller.wav", manifest.sample_rate, &mut observed)?;
    let assistant = track_frames(
        &folder,
        "assistant.wav",
        manifest.sample_rate,
        &mut observed,
    )?;
    for (name, file, metadata) in &observed {
        recheck(&folder, name, file, metadata, false)?;
    }
    recheck(root, call, &folder, &before, true)?;
    let facts = VerifiedAudioMetadata {
        scope,
        message_id: id,
        sender: call,
        manifest_complete: manifest.manifest_complete,
        sample_rate: manifest.sample_rate,
        caller_frames: caller,
        assistant_frames: assistant,
        caller_transcript: transcript["caller"].as_str().unwrap_or(""),
        assistant_transcript: transcript["assistant"].as_str().unwrap_or(""),
    };
    let metadata = project_verified_call_audio(owner, scope, message, Some(&facts))
        .map_err(|_| ArchiveReadError)?
        .call_audio
        .ok_or(ArchiveReadError)?;
    Ok(ObservedArchive {
        metadata,
        call: call.to_owned(),
        folder,
        folder_before: before,
        files: observed,
    })
}
#[cfg(feature = "audited-writer-sqlite")]
#[path = "phone_archive_legacy_history.rs"]
mod legacy_history;
#[cfg(feature = "audited-writer-sqlite")]
pub(crate) use legacy_history::read_history_recording;
#[path = "phone_archive_stream.rs"]
mod stream;
pub use stream::NativePhoneAudioStream;
pub(crate) use stream::{prepare_v1_stream, AudioStreamError};
#[cfg(test)]
#[path = "phone_archive_read_tests.rs"]
mod tests;
