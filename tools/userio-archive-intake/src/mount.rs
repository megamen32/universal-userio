//! Exact operator-approved persistent mount boundary. No runtime fixture path.
use crate::{Failure, Result};
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
const MAX: usize = 2 * 1024 * 1024;
const FS: [&str; 7] = ["ext4", "xfs", "btrfs", "zfs", "nfs", "nfs4", "ceph"];
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub id: u64,
    pub parent: u64,
    pub major: u64,
    pub minor: u64,
    pub root: String,
    pub mountpoint: String,
    pub options: BTreeSet<String>,
    pub fstype: String,
    pub source: String,
    pub superoptions: BTreeSet<String>,
}
fn unescape(s: &str) -> Result<String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let escape: String = chars.by_ref().take(3).collect();
        out.push(match escape.as_str() {
            "040" => ' ',
            "011" => '\t',
            "012" => '\n',
            "134" => '\\',
            _ => return Err(Failure::Unavailable),
        });
    }
    Ok(out)
}
fn canonical_path(s: &str) -> bool {
    Path::new(s).is_absolute()
        && !s.contains('\0')
        && !s.contains("//")
        && (s == "/" || !s.ends_with('/'))
        && !s.split('/').any(|p| p == "." || p == "..")
}
fn number(s: &str) -> Result<u64> {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().map_err(|_| Failure::Unavailable)
    } else {
        Err(Failure::Unavailable)
    }
}
fn options(s: &str) -> BTreeSet<String> {
    s.split(',').map(str::to_string).collect()
}
pub fn parse(text: &str) -> Result<Vec<Mount>> {
    if text.is_empty() || text.len() > MAX {
        return Err(Failure::Unavailable);
    }
    let mut entries = Vec::new();
    let mut ids = BTreeSet::new();
    for line in text.lines() {
        let (left, right) = line.split_once(" - ").ok_or(Failure::Unavailable)?;
        let f: Vec<_> = left.split_ascii_whitespace().collect();
        let t: Vec<_> = right.split_ascii_whitespace().collect();
        if f.len() < 6 || t.len() != 3 {
            return Err(Failure::Unavailable);
        }
        let id = number(f[0])?;
        let parent = number(f[1])?;
        let (a, b) = f[2].split_once(':').ok_or(Failure::Unavailable)?;
        let root = unescape(f[3])?;
        let mountpoint = unescape(f[4])?;
        if id == 0 || !ids.insert(id) || !canonical_path(&mountpoint) || !root.starts_with('/') {
            return Err(Failure::Unavailable);
        }
        entries.push(Mount {
            id,
            parent,
            major: number(a)?,
            minor: number(b)?,
            root,
            mountpoint,
            options: options(f[5]),
            fstype: t[0].into(),
            source: unescape(t[1])?,
            superoptions: options(t[2]),
        });
    }
    if entries.is_empty() {
        Err(Failure::Unavailable)
    } else {
        Ok(entries)
    }
}
fn rw(opts: &BTreeSet<String>) -> bool {
    opts.contains("rw") && !opts.contains("ro")
}
pub fn select(root: &Path, configured: &str, entries: &[Mount]) -> Result<Mount> {
    let approved = Path::new(configured);
    if !canonical_path(configured)
        || configured == "/"
        || !root.starts_with(approved)
        || !root.is_absolute()
    {
        return Err(Failure::Unavailable);
    }
    let mut exact = entries.iter().filter(|m| m.mountpoint == configured);
    let chosen = exact.next().ok_or(Failure::Unavailable)?;
    if exact.next().is_some()
        || !FS.contains(&chosen.fstype.as_str())
        || !rw(&chosen.options)
        || !rw(&chosen.superoptions)
    {
        return Err(Failure::Unavailable);
    }
    for m in entries {
        let p = Path::new(&m.mountpoint);
        if p != approved && p.starts_with(approved) && (root.starts_with(p) || p.starts_with(root))
        {
            return Err(Failure::Unavailable);
        }
    }
    Ok(chosen.clone())
}
pub fn read_text(path: &Path) -> Result<String> {
    let f = File::open(path).map_err(|_| Failure::Unavailable)?;
    let mut bytes = Vec::new();
    f.take((MAX + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Unavailable)?;
    if bytes.len() > MAX {
        return Err(Failure::Unavailable);
    }
    String::from_utf8(bytes).map_err(|_| Failure::Unavailable)
}
pub fn device(meta: &fs::Metadata) -> (u64, u64) {
    (
        libc::major(meta.dev()) as u64,
        libc::minor(meta.dev()) as u64,
    )
}
pub fn verify(root: &Path, configured: &str, source: &Path) -> Result<Mount> {
    let chosen = select(root, configured, &parse(&read_text(source)?)?)?;
    for p in [root, Path::new(configured)] {
        if fs::canonicalize(p).map_err(|_| Failure::Unavailable)? != PathBuf::from(p) {
            return Err(Failure::Unavailable);
        }
        let meta = fs::metadata(p).map_err(|_| Failure::Unavailable)?;
        if !meta.is_dir() || device(&meta) != (chosen.major, chosen.minor) {
            return Err(Failure::Unavailable);
        }
    }
    Ok(chosen)
}
