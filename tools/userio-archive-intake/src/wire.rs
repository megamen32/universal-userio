//! Fixed-member, uncompressed, bounded archive framing and content identity.
use crate::{Failure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    time::Instant,
};

pub const SCOPE: &str = "phone-archive-v1";
pub const NODE: &str = "server-44";
pub const NAMES: [&str; 7] = [
    "assistant.wav",
    "caller.wav",
    "manifest.json",
    "timeline.md",
    "transcript.json",
    "transcript.txt",
    "transcription-job.json",
];
pub const MAX_CALL: u64 = 512 * 1024 * 1024;
pub const MAX_HEADER: u64 = 8192;
pub const MAX_BODY: u64 = 4 + MAX_HEADER + MAX_CALL;
pub const CHUNK: usize = 65536;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Descriptor {
    pub version: u64,
    pub source_node: String,
    pub call_id: String,
    pub account_ref: String,
    pub peer_ref: String,
    pub files: BTreeMap<String, Member>,
    pub fingerprint: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub user_id: String,
    pub account_ref: String,
    pub scope: String,
    pub source_node: String,
    pub peer_refs: Vec<String>,
}

pub fn limit(name: &str) -> u64 {
    if name.ends_with(".wav") {
        256 * 1024 * 1024
    } else {
        131072
    }
}
pub fn lower_hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub fn valid_account(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}
pub fn valid_peer(s: &str) -> bool {
    s.strip_prefix("phone:v1:")
        .is_some_and(|x| lower_hex(x, 64))
}
pub fn valid_uuid(s: &str) -> bool {
    if s.len() != 36 {
        return false;
    }
    s.bytes().enumerate().all(|(i, b)| {
        if [8, 13, 18, 23].contains(&i) {
            b == b'-'
        } else {
            b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
        }
    })
}
pub fn canonical(value: &Value) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| Failure::Invalid)
}
pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn fingerprint(value: &Value) -> Result<String> {
    let mut bare = value.as_object().ok_or(Failure::Invalid)?.clone();
    bare.remove("fingerprint");
    Ok(digest(&canonical(&Value::Object(bare))?))
}
pub fn total(d: &Descriptor) -> u64 {
    d.files.values().map(|m| m.bytes).sum()
}
pub fn validate(value: &Value) -> Result<Descriptor> {
    let d: Descriptor = serde_json::from_value(value.clone()).map_err(|_| Failure::Invalid)?;
    if d.version != 1
        || !valid_uuid(&d.call_id)
        || !valid_account(&d.account_ref)
        || !valid_peer(&d.peer_ref)
        || d.source_node.len() > 128
        || d.files.len() != NAMES.len()
    {
        return Err(Failure::Invalid);
    }
    for name in NAMES {
        let m = d.files.get(name).ok_or(Failure::Invalid)?;
        if m.bytes > limit(name) || !lower_hex(&m.sha256, 64) {
            return Err(Failure::Invalid);
        }
    }
    if total(&d) > MAX_CALL || fingerprint(value)? != d.fingerprint {
        return Err(Failure::Invalid);
    }
    Ok(d)
}
pub fn authorize(scope: &Scope, d: &Descriptor) -> Result<()> {
    let unique: std::collections::BTreeSet<_> = scope.peer_refs.iter().collect();
    if scope.scope != SCOPE
        || scope.source_node != NODE
        || d.source_node != NODE
        || scope.user_id.is_empty()
        || scope.user_id.len() > 4096
        || !valid_account(&scope.account_ref)
        || scope.account_ref != d.account_ref
        || !(1..=4096).contains(&scope.peer_refs.len())
        || unique.len() != scope.peer_refs.len()
        || !scope.peer_refs.iter().all(|p| valid_peer(p))
        || !scope.peer_refs.contains(&d.peer_ref)
    {
        return Err(Failure::Scope);
    }
    Ok(())
}
pub fn value(d: &Descriptor) -> Result<Value> {
    serde_json::to_value(d).map_err(|_| Failure::Invalid)
}
pub fn build(
    call_id: &str,
    account: &str,
    peer: &str,
    files: BTreeMap<String, Member>,
) -> Result<Descriptor> {
    let mut v = serde_json::json!({"version":1,"source_node":NODE,"call_id":call_id,"account_ref":account,"peer_ref":peer,"files":files});
    v["fingerprint"] = Value::String(fingerprint(&v)?);
    validate(&v)
}
pub fn prefix(d: &Descriptor) -> Result<Vec<u8>> {
    let header = canonical(&value(d)?)?;
    if header.is_empty() || header.len() as u64 > MAX_HEADER {
        return Err(Failure::Invalid);
    }
    let mut data = (header.len() as u32).to_be_bytes().to_vec();
    data.extend(header);
    Ok(data)
}
pub fn frame_length(d: &Descriptor) -> Result<u64> {
    Ok(prefix(d)?.len() as u64 + total(d))
}
fn exact(reader: &mut impl Read, output: &mut [u8]) -> Result<()> {
    reader.read_exact(output).map_err(|e| {
        if e.kind() == std::io::ErrorKind::UnexpectedEof {
            Failure::Invalid
        } else {
            Failure::Unavailable
        }
    })
}
pub fn read_header(reader: &mut impl Read, length: u64) -> Result<Descriptor> {
    if length <= 4 || length > MAX_BODY {
        return Err(Failure::Invalid);
    }
    let mut size = [0; 4];
    exact(reader, &mut size)?;
    let n = u32::from_be_bytes(size) as u64;
    if n == 0 || n > MAX_HEADER || 4 + n > length {
        return Err(Failure::Invalid);
    }
    let mut raw = vec![0; n as usize];
    exact(reader, &mut raw)?;
    let value: Value = serde_json::from_slice(&raw).map_err(|_| Failure::Invalid)?;
    let d = validate(&value)?;
    // Canonical roundtrip rejects duplicate JSON keys, whitespace, aliases,
    // and any header not defining exactly the declared body byte count.
    if canonical(&value)? != raw || 4 + n + total(&d) != length {
        return Err(Failure::Invalid);
    }
    Ok(d)
}
pub fn consume_member(
    reader: &mut impl Read,
    member: &Member,
    mut writer: Option<&mut dyn Write>,
    deadline: Instant,
) -> Result<()> {
    let mut hash = Sha256::new();
    let mut remaining = member.bytes;
    let mut buf = [0u8; CHUNK];
    while remaining > 0 {
        if Instant::now() >= deadline {
            return Err(Failure::Unavailable);
        }
        let n = remaining.min(CHUNK as u64) as usize;
        exact(reader, &mut buf[..n])?;
        hash.update(&buf[..n]);
        if let Some(out) = writer.as_mut() {
            out.write_all(&buf[..n]).map_err(|_| Failure::Unavailable)?;
        }
        remaining -= n as u64;
    }
    if format!("{:x}", hash.finalize()) != member.sha256 {
        return Err(Failure::Invalid);
    }
    Ok(())
}
