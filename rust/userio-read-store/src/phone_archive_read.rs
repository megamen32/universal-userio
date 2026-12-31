//! Actual read-only phone v1 archive, using the existing durable global
//! claim and exact live owner/message coordinates held in an immediate tx.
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
fn observe_v1_from_root(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message: &Value,
    root: &File,
    host: &str,
) -> Result<ObservedArchive, ArchiveReadError> {
    if tx.is_autocommit() {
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
    let call = message["sender"]
        .as_str()
        .filter(|s| canonical_call_id(s))
        .ok_or(ArchiveReadError)?;
    let id = message["message_id"].as_str().ok_or(ArchiveReadError)?;
    let live=tx.query_row("SELECT sender,body,direction,received_at FROM messages WHERE user_id=?1 AND conversation_id=?2 AND source='phone' AND message_id=?3 AND deleted_at IS NULL",params![owner.user_id(),current.id,id],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?,row.get::<_,f64>(3)?))).map_err(|_|ArchiveReadError)?;
    if live.0 != call
        || message["body"].as_str() != Some(live.1.as_str())
        || message["direction"].as_str() != Some(live.2.as_str())
        || message["received_at"].as_f64() != Some(live.3)
    {
        return Err(ArchiveReadError);
    }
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
fn parse_range(value: Option<&str>, size: u64) -> Option<(u64, u64, u16)> {
    if size == 0 {
        return None;
    }
    let Some(value) = value.filter(|s| !s.is_empty()) else {
        return Some((0, size - 1, 200));
    };
    let (a, b) = value.strip_prefix("bytes=")?.split_once('-')?;
    let decimal = |s: &str| -> Option<u64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(s.bytes().fold(0u64, |n, b| {
            n.saturating_mul(10).saturating_add(u64::from(b - b'0'))
        }))
    };
    let (start, end) = if a.is_empty() {
        let suffix = decimal(b)?;
        if suffix == 0 {
            return None;
        }
        (size.saturating_sub(suffix), size - 1)
    } else {
        let start = decimal(a)?;
        let end = if b.is_empty() {
            size - 1
        } else {
            decimal(b)?.min(size - 1)
        };
        (start, end)
    };
    if start >= size || end < start {
        return None;
    }
    Some((start, end, 206))
}
#[derive(Debug)]
pub(crate) enum AudioStreamError {
    Unavailable,
    Unsatisfiable(u64),
}
/// Only a selected, verified v1 track can construct this bounded stream;
/// no public descriptor/path or arbitrary seek.
pub struct NativePhoneAudioStream {
    root: File,
    root_before: Metadata,
    archive: ObservedArchive,
    index: usize,
    track: &'static str,
    range: (u64, u64, u16),
    remaining: u64,
    size: u64,
    fixed_root: bool,
}
impl NativePhoneAudioStream {
    fn from_observation(
        root: File,
        archive: ObservedArchive,
        track: &str,
        range: Option<&str>,
        fixed_root: bool,
    ) -> Result<Self, AudioStreamError> {
        use std::io::{Seek, SeekFrom};
        let track = match track {
            "caller" => "caller",
            "assistant" => "assistant",
            _ => return Err(AudioStreamError::Unavailable),
        };
        let name = format!("{track}.wav");
        let index = archive
            .files
            .iter()
            .position(|(leaf, _, _)| leaf == &name)
            .ok_or(AudioStreamError::Unavailable)?;
        let size = archive.files[index].2.len();
        let range = parse_range(range, size).ok_or(AudioStreamError::Unsatisfiable(size))?;
        let root_before = root.metadata().map_err(|_| AudioStreamError::Unavailable)?;
        let mut result = Self {
            root,
            root_before,
            archive,
            index,
            track,
            remaining: range.1 - range.0 + 1,
            range,
            size,
            fixed_root,
        };
        result
            .recheck_all()
            .map_err(|_| AudioStreamError::Unavailable)?;
        result.archive.files[index]
            .1
            .seek(SeekFrom::Start(range.0))
            .map_err(|_| AudioStreamError::Unavailable)?;
        Ok(result)
    }
    fn recheck_all(&self) -> Result<(), ArchiveReadError> {
        if self.fixed_root {
            let named = legacy_root()?.metadata().map_err(|_| ArchiveReadError)?;
            if !identity(&self.root_before, &named) {
                return Err(ArchiveReadError);
            }
        }
        recheck(
            &self.root,
            &self.archive.call,
            &self.archive.folder,
            &self.archive.folder_before,
            true,
        )?;
        for (name, file, metadata) in &self.archive.files {
            recheck(&self.archive.folder, name, file, metadata, false)?;
        }
        Ok(())
    }
    pub fn verify_before_response(&self)->bool{self.recheck_all().is_ok()}
    pub fn status(&self) -> u16 {
        self.range.2
    }
    pub fn content_length(&self) -> u64 {
        self.range.1 - self.range.0 + 1
    }
    pub fn content_range(&self) -> Option<String> {
        (self.range.2 == 206)
            .then(|| format!("bytes {}-{}/{}", self.range.0, self.range.1, self.size))
    }
    pub fn track(&self) -> &'static str {
        self.track
    }
    pub fn read_next(&mut self, buffer: &mut [u8; 65536]) -> std::io::Result<usize> {
        let invalid = || std::io::Error::other("archive observation changed");
        if self.remaining == 0 {
            return Ok(0);
        }
        let (name, file, before) = &mut self.archive.files[self.index];
        recheck(&self.archive.folder, name, file, before, false).map_err(|_| invalid())?;
        let length = self.remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..length])?;
        recheck(&self.archive.folder, name, file, before, false).map_err(|_| invalid())?;
        self.remaining -= length as u64;
        if self.remaining == 0 {
            self.recheck_all().map_err(|_| invalid())?;
        }
        Ok(length)
    }
}
pub(crate) fn prepare_v1_stream(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message: &Value,
    track: &str,
    range: Option<&str>,
) -> Result<NativePhoneAudioStream, AudioStreamError> {
    let (root, archive) = observe_v1_recording(tx, owner, conversation, message)
        .map_err(|_| AudioStreamError::Unavailable)?;
    NativePhoneAudioStream::from_observation(root, archive, track, range, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, os::unix::fs::PermissionsExt};
    #[test]
    fn exact_legacy_audio_range_and_bounded_stream() {
        assert_eq!(parse_range(None, 46), Some((0, 45, 200)));
        assert_eq!(parse_range(Some("bytes=1-3"), 46), Some((1, 3, 206)));
        assert_eq!(parse_range(Some("bytes=-2"), 46), Some((44, 45, 206)));
        assert_eq!(parse_range(Some("bytes=44-100"), 46), Some((44, 45, 206)));
        for range in [
            "bytes=46-",
            "bytes=-0",
            "bytes=4-1",
            "bytes=1-2,3-4",
            "bytes=-",
            "items=1-2",
        ] {
            assert_eq!(parse_range(Some(range), 46), None);
        }
    }
    #[test]
    fn exact_v1_archive_claim_and_descriptor_receipt_only_current_owner() {
        let call = "01234567-89ab-cdef-0123-456789abcdef";
        let root =
            std::env::temp_dir().join(format!("userio-native-phone-v1-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let folder = root.join(call);
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        let fingerprint = "a".repeat(64);
        let claim = json!({"schema":"phone-archive-v1","user_id":"owner","account_ref":"phone:fixture","peer_ref":"44","call_id":call,"fingerprint":fingerprint});
        let mut receipt = claim.clone();
        receipt["host"] = json!("server-44");
        receipt["bytes"] = json!(88);
        receipt["published"] = json!(true);
        fs::write(folder.join("reserve-source.json"), receipt.to_string()).unwrap();
        fs::write(folder.join("manifest.json"),json!({"callId":call,"peerFields":{"accountRef":"phone:fixture","peerRef":"44"},"sampleRate":8000,"complete":true}).to_string()).unwrap();
        let mut wav = vec![0u8; 46];
        wav[0..4].copy_from_slice(b"RIFF");
        wav[4..8].copy_from_slice(&38u32.to_le_bytes());
        wav[8..16].copy_from_slice(b"WAVEfmt ");
        wav[16..20].copy_from_slice(&16u32.to_le_bytes());
        wav[20..22].copy_from_slice(&1u16.to_le_bytes());
        wav[22..24].copy_from_slice(&1u16.to_le_bytes());
        wav[24..28].copy_from_slice(&8000u32.to_le_bytes());
        wav[28..32].copy_from_slice(&16000u32.to_le_bytes());
        wav[32..34].copy_from_slice(&2u16.to_le_bytes());
        wav[34..36].copy_from_slice(&16u16.to_le_bytes());
        wav[36..40].copy_from_slice(b"data");
        wav[40..44].copy_from_slice(&2u32.to_le_bytes());
        for track in ["caller.wav", "assistant.wav"] {
            fs::write(folder.join(track), &wav).unwrap();
        }
        fs::write(
            folder.join("live-transcript.json"),
            r#"{"caller":"fixture caller","assistant":"fixture assistant"}"#,
        )
        .unwrap();
        fs::write(folder.join("transcript.json"),json!({"callId":call,"tracks":{"caller":{"segments":[{"text":"final one"},{"text":"final two"}]}}}).to_string()).unwrap();
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT);CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT);CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT);CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,deleted_at REAL);INSERT INTO conversations VALUES('owner','chat','phone','phone:fixture','44');").unwrap();
        let id = format!("agentcall-archive-{call}");
        let msg = json!({"source":"phone","message_id":id,"sender":call,"body":"Звонок завершён","direction":"system","received_at":1.0});
        db.execute("INSERT INTO messages VALUES('owner','chat','phone',?1,?2,'Звонок завершён','system',1,NULL)",rusqlite::params![id,call]).unwrap();
        db.execute(
            "INSERT INTO settings VALUES(?1,?2)",
            rusqlite::params![
                format!("agentcall_archive_owner_v1:{call}"),
                claim.to_string()
            ],
        )
        .unwrap();
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        let root_file = std::fs::File::open(&root).unwrap();
        let owner = crate::AdmittedOwner::from_admission("owner").unwrap();
        let result = read_v1_from_root(&tx, &owner, "chat", &msg, &root_file, "server-44").unwrap();
        assert_eq!(result["complete"], true);
        assert_eq!(result["tracks"][0]["transcript"], "final one\nfinal two");
        assert_eq!(result["tracks"][1]["transcript"], "fixture assistant");
        let archive =
            observe_v1_from_root(&tx, &owner, "chat", &msg, &root_file, "server-44").unwrap();
        let mut track = NativePhoneAudioStream::from_observation(
            root_file.try_clone().unwrap(),
            archive,
            "caller",
            Some("bytes=0-3"),
            false,
        )
        .unwrap();
        let mut data = [0u8; 65536];
        assert_eq!(track.read_next(&mut data).unwrap(), 4);
        assert_eq!(&data[..4], b"RIFF");
        assert_eq!(track.read_next(&mut data).unwrap(), 0);
        let foreign = crate::AdmittedOwner::from_admission("other").unwrap();
        assert!(read_v1_from_root(&tx, &foreign, "chat", &msg, &root_file, "server-44").is_err());
        fs::remove_file(folder.join("assistant.wav")).unwrap();
        std::os::unix::fs::symlink("caller.wav", folder.join("assistant.wav")).unwrap();
        assert!(read_v1_from_root(&tx, &owner, "chat", &msg, &root_file, "server-44").is_err());
    }
}
