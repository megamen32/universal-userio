//! Read-only legacy staged upload status. Only metadata leaves this boundary;
//! any non-null retained data is integrity-checked in bounded SQLite BLOB
//! reads on the selected snapshot, never returned or forwarded to a provider.
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;

const MAX_STORAGE_BYTES: u64 = 1_000_000_000;
const CHUNK: usize = 64 * 1024;

#[derive(Debug)]
pub(crate) enum UploadStatusError {
    Refused(&'static str),
    Unavailable,
}
impl From<rusqlite::Error> for UploadStatusError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}
type Result<T> = std::result::Result<T, UploadStatusError>;
fn refusal(reason: &'static str) -> UploadStatusError {
    UploadStatusError::Refused(reason)
}
pub(crate) struct SourceUploadScope<'a> {
    pub(crate) account_ref: &'a str,
    pub(crate) conversation_id: &'a str,
    pub(crate) source_message_id: &'a str,
}

fn request_id_valid(id: &str) -> bool {
    (16..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":_-".contains(&b))
}
fn hex_digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// Existing stage_bytes stores compact sorted Unicode JSON. Restrict its
/// source binding to canonical strings/integers/arrays/objects; never
/// approximate Python's float spelling or accept duplicate keys.
fn canonical(value: &Value) -> Result<String> {
    let out = match value {
        Value::Null => "null".into(),
        Value::Bool(v) => v.to_string(),
        Value::Number(v) if v.is_i64() || v.is_u64() => v.to_string(),
        Value::String(v) => {
            serde_json::to_string(v).map_err(|_| refusal("upload_metadata_conflict"))?
        }
        Value::Array(values) => format!(
            "[{}]",
            values
                .iter()
                .map(canonical)
                .collect::<Result<Vec<_>>>()?
                .join(",")
        ),
        Value::Object(map) => {
            let mut keys: Vec<_> = map.keys().collect();
            keys.sort_unstable();
            let parts = keys
                .into_iter()
                .map(|k| {
                    Ok(format!(
                        "{}:{}",
                        serde_json::to_string(k)
                            .map_err(|_| refusal("upload_metadata_conflict"))?,
                        canonical(&map[k])?
                    ))
                })
                .collect::<Result<Vec<_>>>()?;
            format!("{{{}}}", parts.join(","))
        }
        _ => return Err(refusal("upload_metadata_conflict")),
    };
    Ok(out)
}
fn parse_canonical(raw: &str) -> Result<Value> {
    let value: Value =
        serde_json::from_str(raw).map_err(|_| refusal("upload_metadata_conflict"))?;
    if canonical(&value)? != raw {
        return Err(refusal("upload_metadata_conflict"));
    }
    Ok(value)
}
fn plain_filename(name: &str) -> bool {
    (1..=128).contains(&name.chars().count())
        && !matches!(name, "." | "..")
        && !name
            .chars()
            .any(|c| matches!(c, '/' | '\\') || (c as u32) < 32 || c as u32 == 127)
}
fn mime_part(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
}
fn mime_type(value: &str) -> bool {
    value.len() <= 128
        && value
            .split_once('/')
            .is_some_and(|(a, b)| mime_part(a) && mime_part(b))
}
fn verify_blob(db: &Connection, rowid: i64, size: u64, sha: &str) -> Result<()> {
    let mut blob = db.blob_open("main", "messenger_uploads", "data", rowid, true)?;
    if blob.len() as u64 != size {
        return Err(refusal("upload_bytes_conflict"));
    }
    let mut remaining = size;
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; CHUNK];
    while remaining > 0 {
        let n = remaining.min(CHUNK as u64) as usize;
        blob.read_exact(&mut buffer[..n])
            .map_err(|_| UploadStatusError::Unavailable)?;
        digest.update(&buffer[..n]);
        remaining -= n as u64;
    }
    if format!("{:x}", digest.finalize()) != sha {
        return Err(refusal("upload_bytes_conflict"));
    }
    Ok(())
}

pub(crate) fn read_status_in_snapshot(
    db: &Connection,
    owner: &str,
    scope: &SourceUploadScope<'_>,
    request_id: &str,
    now: f64,
) -> Result<Value> {
    if db.is_autocommit() || owner.is_empty() || !now.is_finite() {
        return Err(UploadStatusError::Unavailable);
    }
    if !request_id_valid(request_id) {
        return Err(refusal("request_id_required"));
    }
    // Existing status_for treats genuinely absent storage/row as absent,
    // never initializes or modifies it. A view replacing the table is not proof.
    let object: Option<String> = db
        .query_row(
            "SELECT type FROM main.sqlite_schema WHERE name='messenger_uploads' COLLATE BINARY",
            [],
            |r| r.get(0),
        )
        .optional()?;
    match object.as_deref() {
        None => return Ok(json!({"state":"absent"})),
        Some("table") => {}
        _ => return Err(UploadStatusError::Unavailable),
    }
    let mut stmt=db.prepare("SELECT rowid,id,binding,metadata,hash,typeof(data),length(data),expires_at,action_id
        FROM main.messenger_uploads WHERE user_id=?1 COLLATE BINARY AND request_id=?2 COLLATE BINARY LIMIT 2")?;
    let mut rows = stmt.query(params![owner, request_id])?;
    let Some(row) = rows.next()? else {
        return Ok(json!({"state":"absent"}));
    };
    let rowid: i64 = row.get(0)?;
    let id: String = row.get(1)?;
    let raw_binding: String = row.get(2)?;
    let raw_metadata: String = row.get(3)?;
    let hash: String = row.get(4)?;
    let data_type: String = row.get(5)?;
    let length: Option<i64> = row.get(6)?;
    let expires: f64 = row.get(7)?;
    let action: String = row.get(8)?;
    if rows.next()?.is_some() || !expires.is_finite() {
        return Err(UploadStatusError::Unavailable);
    }
    drop(rows);
    drop(stmt);
    let binding = parse_canonical(&raw_binding)?;
    for (field, expected) in [
        ("account_ref", scope.account_ref),
        ("conversation_id", scope.conversation_id),
        ("source_message_id", scope.source_message_id),
    ] {
        if binding.get(field).and_then(Value::as_str) != Some(expected) {
            return Err(refusal("upload_source_conflict"));
        }
    }
    let metadata = parse_canonical(&raw_metadata)?;
    if format!(
        "{:x}",
        Sha256::digest(
            format!("{{\"binding\":{raw_binding},\"metadata\":{raw_metadata}}}").as_bytes()
        )
    ) != hash
    {
        return Err(refusal("upload_metadata_conflict"));
    }
    let expected_id = format!(
        "upload_{:x}",
        Sha256::digest(format!("{owner}\0{request_id}").as_bytes())
    );
    let fields = metadata
        .as_object()
        .ok_or_else(|| refusal("upload_metadata_conflict"))?;
    if fields.len() != 5
        || id != expected_id
        || metadata["upload_id"].as_str() != Some(id.as_str())
        || !metadata["filename"].as_str().is_some_and(plain_filename)
        || !metadata["mime_type"].as_str().is_some_and(mime_type)
    {
        return Err(refusal("upload_metadata_conflict"));
    }
    let size = metadata["size"]
        .as_u64()
        .ok_or_else(|| refusal("upload_metadata_conflict"))?;
    let sha = metadata["sha256"]
        .as_str()
        .filter(|v| hex_digest(v))
        .ok_or_else(|| refusal("upload_metadata_conflict"))?;
    if size == 0 || size > MAX_STORAGE_BYTES {
        return Err(refusal("upload_bytes_conflict"));
    }
    let present = match (data_type.as_str(), length) {
        ("null", None) => false,
        ("blob", Some(n)) if u64::try_from(n).ok() == Some(size) => {
            verify_blob(db, rowid, size, sha)?;
            true
        }
        _ => return Err(refusal("upload_bytes_conflict")),
    };
    let expired = expires <= now;
    let state = match (present, expired, action.is_empty()) {
        (false, true, _) => "expired_or_consumed",
        (false, false, _) => "consumed",
        (true, true, _) => "expired",
        (true, false, false) => "bound",
        (true, false, true) => "staged",
    };
    let mut output = metadata;
    output["state"] = json!(state);
    output["expires_at"] = json!(expires);
    output["action_id"] = json!((!action.is_empty()).then_some(action));
    Ok(output)
}

#[cfg(test)]
#[path = "source_upload_status_tests.rs"]
mod tests;
