//! Native bounded file IO, complete metadata validation, durable receipts.
use crate::{
    wire::{self, Descriptor, Member, Scope, CHUNK, NAMES},
    Failure, Result,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    path::Path,
    time::Instant,
};

pub const RECEIPT: &str = "reserve-source.json";
const MAX_ARCHIVES: usize = 10000;
const DISK_BUDGET: u64 = 5 * 1024 * 1024 * 1024;
const FREE_RESERVE: u64 = 20 * 1024 * 1024 * 1024;
fn unavailable<T>(r: std::io::Result<T>) -> Result<T> {
    r.map_err(|_| Failure::Unavailable)
}
fn cpath(p: &Path) -> Result<CString> {
    CString::new(p.as_os_str().as_bytes()).map_err(|_| Failure::Invalid)
}

pub struct Dir(pub File);
impl Dir {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self(unavailable(
            OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(path),
        )?))
    }
    fn open_at(&self, name: &str, flags: i32, mode: u32) -> Result<File> {
        let name = CString::new(name).map_err(|_| Failure::Invalid)?;
        let fd = unsafe {
            libc::openat(
                self.0.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                mode as libc::mode_t,
            )
        };
        if fd < 0 {
            return Err(Failure::Unavailable);
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    pub fn regular(&self, name: &str, limit: u64) -> Result<(File, u64)> {
        let file = self.open_at(name, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
        let meta = unavailable(file.metadata())?;
        if !meta.is_file() || meta.len() > limit {
            return Err(Failure::Invalid);
        }
        Ok((file, meta.len()))
    }
    pub fn output(&self, name: &str) -> Result<File> {
        self.open_at(name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600)
    }
    pub fn sync(&self) -> Result<()> {
        unavailable(self.0.sync_all())
    }
}

// serde_json Value ordinarily accepts duplicate keys; metadata identities
// must never depend on ambiguous parser overwrite behavior.
struct Strict(Value);
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = Strict;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                write!(f, "unambiguous JSON")
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Bool(v)))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::from(v)))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::from(v)))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Strict, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| Strict(Value::Number(n)))
                    .ok_or(E::custom("number invalid"))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::String(v.to_string())))
            }
            fn visit_string<E: serde::de::Error>(
                self,
                v: String,
            ) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::String(v)))
            }
            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<Strict, A::Error> {
                let mut v = Vec::new();
                while let Some(Strict(item)) = seq.next_element()? {
                    v.push(item);
                }
                Ok(Strict(Value::Array(v)))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Strict, A::Error> {
                let mut values = serde_json::Map::new();
                while let Some((key, Strict(item))) = map.next_entry::<String, Strict>()? {
                    if values.insert(key, item).is_some() {
                        return Err(serde::de::Error::custom("duplicate key"));
                    }
                }
                Ok(Strict(Value::Object(values)))
            }
        }
        d.deserialize_any(V)
    }
}
pub fn read_json(dir: &Dir, name: &str, limit: u64) -> Result<Value> {
    let (file, length) = dir.regular(name, limit)?;
    let mut raw = Vec::new();
    unavailable(file.take(limit + 1).read_to_end(&mut raw))?;
    if raw.len() as u64 != length {
        return Err(Failure::Invalid);
    }
    serde_json::from_slice::<Strict>(&raw)
        .map(|s| s.0)
        .map_err(|_| Failure::Invalid)
}
pub fn metadata(dir: &Dir, d: &Descriptor) -> Result<()> {
    let manifest = read_json(dir, "manifest.json", 65536)?;
    let transcript = read_json(dir, "transcript.json", 131072)?;
    let job = read_json(dir, "transcription-job.json", 131072)?;
    if [&manifest, &transcript, &job]
        .iter()
        .any(|v| v.get("callId").and_then(Value::as_str) != Some(d.call_id.as_str()))
        || manifest.get("complete").and_then(Value::as_bool) != Some(true)
        || manifest.get("finishedAt").and_then(Value::as_str).is_none()
        || job.get("status").and_then(Value::as_str) != Some("COMPLETE")
        || !transcript.get("tracks").is_some_and(Value::is_object)
        || manifest
            .pointer("/peerFields/accountRef")
            .and_then(Value::as_str)
            != Some(d.account_ref.as_str())
        || manifest
            .pointer("/peerFields/peerRef")
            .and_then(Value::as_str)
            != Some(d.peer_ref.as_str())
    {
        return Err(Failure::Invalid);
    }
    Ok(())
}
pub fn inspect(dir: &Dir) -> Result<BTreeMap<String, Member>> {
    let mut result = BTreeMap::new();
    let mut total = 0u64;
    for name in NAMES {
        let (mut f, length) = dir.regular(name, wire::limit(name))?;
        total = total.checked_add(length).ok_or(Failure::Invalid)?;
        if total > wire::MAX_CALL {
            return Err(Failure::Invalid);
        }
        let mut hash = Sha256::new();
        let mut remaining = length;
        let mut buf = [0u8; CHUNK];
        while remaining > 0 {
            let n = remaining.min(CHUNK as u64) as usize;
            f.read_exact(&mut buf[..n]).map_err(|_| Failure::Invalid)?;
            hash.update(&buf[..n]);
            remaining -= n as u64;
        }
        if unavailable(f.read(&mut buf[..1]))? != 0 {
            return Err(Failure::Invalid);
        }
        result.insert(
            name.into(),
            Member {
                bytes: length,
                sha256: format!("{:x}", hash.finalize()),
            },
        );
    }
    Ok(result)
}
pub fn receive(
    reader: &mut impl Read,
    d: &Descriptor,
    dir: Option<&Dir>,
    deadline: Instant,
) -> Result<()> {
    for name in NAMES {
        let mut output = dir.map(|x| x.output(name)).transpose()?;
        wire::consume_member(
            reader,
            &d.files[name],
            output.as_mut().map(|o| o as &mut dyn Write),
            deadline,
        )?;
        if let Some(f) = output {
            unavailable(f.sync_all())?;
        }
    }
    Ok(())
}
pub fn emit(dir: &Dir, d: &Descriptor, out: &mut impl Write, deadline: Instant) -> Result<()> {
    unavailable(out.write_all(&wire::prefix(d)?))?;
    for name in NAMES {
        let (mut file, len) = dir.regular(name, wire::limit(name))?;
        if len != d.files[name].bytes {
            return Err(Failure::Invalid);
        }
        wire::consume_member(&mut file, &d.files[name], Some(out), deadline)?;
        if unavailable(file.read(&mut [0u8; 1]))? != 0 {
            return Err(Failure::Invalid);
        }
    }
    unavailable(out.flush())
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    schema: String,
    host: String,
    user_id: String,
    account_ref: String,
    peer_ref: String,
    call_id: String,
    fingerprint: String,
    bytes: u64,
    pub published: bool,
}
impl Receipt {
    pub fn new(s: &Scope, d: &Descriptor, published: bool) -> Self {
        Self {
            schema: wire::SCOPE.into(),
            host: wire::NODE.into(),
            user_id: s.user_id.clone(),
            account_ref: d.account_ref.clone(),
            peer_ref: d.peer_ref.clone(),
            call_id: d.call_id.clone(),
            fingerprint: d.fingerprint.clone(),
            bytes: wire::total(d),
            published,
        }
    }
}
pub fn existing(dir: &Dir, scope: &Scope, d: &Descriptor, verify: bool) -> Result<Receipt> {
    let result = (|| {
        let receipt: Receipt =
            serde_json::from_value(read_json(dir, RECEIPT, 8192)?).map_err(|_| Failure::Invalid)?;
        if receipt != Receipt::new(scope, d, receipt.published)
            || (verify && inspect(dir)? != d.files)
        {
            return Err(Failure::Collision);
        }
        Ok(receipt)
    })();
    result.map_err(|_| Failure::Collision)
}
pub fn commit_receipt(folder: &Path, receipt: &Receipt) -> Result<()> {
    let mut temp = unavailable(
        tempfile::Builder::new()
            .prefix(".receipt-")
            .tempfile_in(folder),
    )?;
    unavailable(temp.write_all(&wire::canonical(
        &serde_json::to_value(receipt).map_err(|_| Failure::Invalid)?,
    )?))?;
    unavailable(temp.as_file().sync_all())?;
    temp.persist(folder.join(RECEIPT))
        .map_err(|_| Failure::Unavailable)?;
    Dir::open(folder)?.sync()
}
pub fn install_noreplace(staged: &Path, destination: &Path) -> Result<()> {
    let from = cpath(staged)?;
    let to = cpath(destination)?;
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc != 0 {
        let e = std::io::Error::last_os_error().raw_os_error();
        return Err(if matches!(e, Some(libc::EEXIST | libc::ENOTEMPTY)) {
            Failure::Collision
        } else {
            Failure::Unavailable
        });
    }
    Ok(())
}
pub fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(Failure::Unavailable),
    }
}
pub fn free_bytes(path: &Path) -> Result<u64> {
    let path = cpath(path)?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(Failure::Unavailable);
    }
    let s = unsafe { stat.assume_init() };
    s.f_bavail
        .checked_mul(s.f_frsize)
        .ok_or(Failure::Unavailable)
}
pub fn budget(root: &Path, incoming: u64, free: u64) -> Result<()> {
    let mut used = 0u64;
    let mut count = 0usize;
    for (index, entry) in unavailable(fs::read_dir(root))?.enumerate() {
        if index >= MAX_ARCHIVES {
            return Err(Failure::Unavailable);
        }
        let entry = unavailable(entry)?;
        if !unavailable(entry.file_type())?.is_dir() || !exists(&entry.path().join(RECEIPT))? {
            continue;
        }
        count += 1;
        let dir = Dir::open(&entry.path())?;
        for name in NAMES {
            let (_, len) = dir.regular(name, wire::limit(name))?;
            used = used.checked_add(len).ok_or(Failure::Unavailable)?;
        }
        if used > DISK_BUDGET {
            return Err(Failure::Unavailable);
        }
    }
    if count >= MAX_ARCHIVES
        || used.checked_add(incoming).ok_or(Failure::Unavailable)? > DISK_BUDGET
        || free < FREE_RESERVE + incoming
    {
        return Err(Failure::Unavailable);
    }
    Ok(())
}
