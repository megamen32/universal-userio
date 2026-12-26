//! Native archive transaction. Python owns only existing database authorization/publication.
use crate::{
    files::{self, Dir, Receipt},
    mount::{self, Mount},
    wire::{self, Descriptor, Scope},
    Failure, Result,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, Read, Write},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_CONTROL: u64 = 1024 * 1024;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub root: PathBuf,
    pub mountpoint: String,
    pub scope: Scope,
    pub length: u64,
    #[cfg(feature = "fixture-mountinfo")]
    pub fixture_mountinfo: Option<PathBuf>,
    #[cfg(feature = "fixture-mountinfo")]
    pub fixture_free_bytes: Option<u64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prepare {
    pub root: PathBuf,
    pub call_id: String,
    pub account_ref: String,
    pub peer_ref: String,
}

pub fn line(reader: &mut impl BufRead, max: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    reader
        .take(max + 1)
        .read_until(b'\n', &mut data)
        .map_err(|_| Failure::Unavailable)?;
    if data.is_empty() || data.last() != Some(&b'\n') || data.len() as u64 > max {
        return Err(Failure::Invalid);
    }
    data.pop();
    Ok(data)
}
pub fn read_config<T: serde::de::DeserializeOwned>(reader: &mut impl BufRead) -> Result<T> {
    serde_json::from_slice(&line(reader, MAX_CONTROL)?).map_err(|_| Failure::Invalid)
}
pub fn response(out: &mut impl Write, value: Value) -> Result<()> {
    out.write_all(&wire::canonical(&value)?)
        .and_then(|_| out.write_all(b"\n"))
        .and_then(|_| out.flush())
        .map_err(|_| Failure::Unavailable)
}
fn command(reader: &mut impl BufRead, expected: &[u8]) -> Result<()> {
    if line(reader, 32)? == expected {
        Ok(())
    } else {
        Err(Failure::Invalid)
    }
}
impl Config {
    fn mount_source(&self) -> &Path {
        #[cfg(feature = "fixture-mountinfo")]
        if let Some(path) = &self.fixture_mountinfo {
            return path;
        }
        Path::new("/proc/self/mountinfo")
    }
    fn free_bytes(&self) -> Result<u64> {
        #[cfg(feature = "fixture-mountinfo")]
        if let Some(value) = self.fixture_free_bytes {
            return Ok(value);
        }
        files::free_bytes(&self.root)
    }
    fn verify(&self) -> Result<Mount> {
        mount::verify(&self.root, &self.mountpoint, self.mount_source())
    }
    fn same(&self, original: &Mount) -> Result<()> {
        if self.verify()? == *original {
            Ok(())
        } else {
            Err(Failure::Unavailable)
        }
    }
}
struct Ready {
    stage: Option<tempfile::TempDir>,
    path: PathBuf,
    receipt: Receipt,
}
fn stage(
    config: &Config,
    reader: &mut impl Read,
    d: &Descriptor,
    original: &Mount,
    deadline: Instant,
) -> Result<Ready> {
    let folder = config.root.join(&d.call_id);
    config.same(original)?;
    if files::exists(&folder)? {
        let dir = Dir::open(&folder).map_err(|_| Failure::Collision)?;
        files::existing(&dir, &config.scope, d, false)?;
        files::receive(reader, d, None, deadline)?;
        config.same(original)?;
        let dir = Dir::open(&folder).map_err(|_| Failure::Collision)?;
        let receipt = files::existing(&dir, &config.scope, d, true)?;
        files::metadata(&dir, d)?;
        return Ok(Ready {
            stage: None,
            path: folder,
            receipt,
        });
    }
    files::budget(&config.root, wire::total(d), config.free_bytes()?)?;
    let temp = tempfile::Builder::new()
        .prefix(".reserve-push-")
        .tempdir_in(&config.root)
        .map_err(|_| Failure::Unavailable)?;
    let path = temp.path().join(&d.call_id);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .map_err(|_| Failure::Unavailable)?;
    let dir = Dir::open(&path)?;
    config.same(original)?;
    if mount::device(&dir.0.metadata().map_err(|_| Failure::Unavailable)?)
        != (original.major, original.minor)
    {
        return Err(Failure::Unavailable);
    }
    files::receive(reader, d, Some(&dir), deadline)?;
    config.same(original)?;
    files::metadata(&dir, d)?;
    let receipt = Receipt::new(&config.scope, d, false);
    files::commit_receipt(&path, &receipt)?;
    Ok(Ready {
        stage: Some(temp),
        path,
        receipt,
    })
}
pub fn receive(config: Config, reader: &mut impl BufRead, out: &mut impl Write) -> Result<()> {
    let original = config.verify()?;
    response(out, json!({"status":"configured"}))?;
    let deadline = Instant::now() + Duration::from_secs(120);
    let d = wire::read_header(reader, config.length)?;
    wire::authorize(&config.scope, &d)?;
    let ready = stage(&config, reader, &d, &original, deadline)?;
    response(
        out,
        json!({"status":"ready","descriptor":d,"directory":ready.path,"published":ready.receipt.published,"staged":ready.stage.is_some()}),
    )?;
    // Python verifies existing UserIO ownership and WAV semantics before
    // requesting commit. EOF, invalid commands and process failure drop only
    // this private stage. No in-flight partial archive becomes visible.
    command(reader, b"commit")?;
    config.same(&original)?;
    let folder = config.root.join(&d.call_id);
    if ready.stage.is_some() {
        files::install_noreplace(&ready.path, &folder)?;
        Dir::open(&config.root)?.sync()?;
    }
    response(out, json!({"status":"committed"}))?;
    // Python now reconciles the one exact passive DB receipt. If it fails or
    // disappears, leave a complete pending archive, never a second copy.
    command(reader, b"publish")?;
    config.same(&original)?;
    let dir = Dir::open(&folder).map_err(|_| Failure::Collision)?;
    let old = files::existing(&dir, &config.scope, &d, true)?;
    if !old.published {
        files::commit_receipt(&folder, &Receipt::new(&config.scope, &d, true))?;
    }
    response(out, json!({"status":"published"}))
}
pub fn prepare(config: Prepare, out: &mut impl Write) -> Result<()> {
    if !wire::valid_uuid(&config.call_id)
        || !wire::valid_account(&config.account_ref)
        || !wire::valid_peer(&config.peer_ref)
    {
        return Err(Failure::Invalid);
    }
    let folder = config.root.join(&config.call_id);
    let dir = Dir::open(&folder)?;
    let d = wire::build(
        &config.call_id,
        &config.account_ref,
        &config.peer_ref,
        files::inspect(&dir)?,
    )?;
    files::metadata(&dir, &d)?;
    response(
        out,
        json!({"status":"ready","descriptor":d,"length":wire::frame_length(&d)?}),
    )?;
    files::emit(&dir, &d, out, Instant::now() + Duration::from_secs(120))
}
