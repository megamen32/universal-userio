//! Candidate backup artifact only. The existing retained SQLite source is
//! copied by its own backup handle into exclusive, private destination files.
//! No global rollback authority, activation, source mutation or readback data.
use super::{check_snapshot_integrity, copy_snapshot_into, snapshot_shape, PendingBackupRecovery};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs::{self, File, Metadata, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawFd, FromRawFd},
    },
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug)]
pub(in super::super::super::super::super::super) enum DurableSnapshotError {
    SourceChanged,
    UnsafeDirectory,
    UnsafeFile,
    Occupied,
    Io,
    Snapshot,
    Readback,
}
use DurableSnapshotError::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Identity {
    dev: u64,
    ino: u64,
    uid: u32,
    gid: u32,
    mode: u32,
}
fn id(meta: &Metadata) -> Identity {
    Identity {
        dev: meta.dev(),
        ino: meta.ino(),
        uid: meta.uid(),
        gid: meta.gid(),
        mode: meta.mode(),
    }
}
fn stable(meta: &Metadata) -> (Identity, u64, u64, i64, i64, i64, i64) {
    (
        id(meta),
        meta.nlink(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    )
}
fn current_owner() -> (u32, u32) {
    unsafe { (libc::geteuid(), libc::getegid()) }
}

fn inspect_directory(
    path: &Path,
    owner: (u32, u32),
) -> Result<Vec<Identity>, DurableSnapshotError> {
    if !path.is_absolute() || path.parent().is_none() {
        return Err(UnsafeDirectory);
    }
    let mut chain = Vec::new();
    let mut prefix = PathBuf::new();
    for component in path.components() {
        if !matches!(component, Component::RootDir | Component::Normal(_)) {
            return Err(UnsafeDirectory);
        }
        prefix.push(component.as_os_str());
        let meta = fs::symlink_metadata(&prefix).map_err(|_| UnsafeDirectory)?;
        let fact = id(&meta);
        if !meta.is_dir()
            || !(fact.uid == 0 || fact.uid == owner.0)
            || !(fact.mode & 0o022 == 0 || (fact.uid == 0 && fact.mode & 0o1000 != 0))
        {
            return Err(UnsafeDirectory);
        }
        chain.push(fact);
    }
    let last = chain.last().ok_or(UnsafeDirectory)?;
    if last.uid != owner.0 || last.gid != owner.1 || last.mode & 0o7777 != 0o700 {
        return Err(UnsafeDirectory);
    }
    Ok(chain)
}
struct Directory {
    path: PathBuf,
    owner: (u32, u32),
    chain: Vec<Identity>,
    file: File,
}
impl Directory {
    fn open(path: &Path) -> Result<Self, DurableSnapshotError> {
        let owner = current_owner();
        let chain = inspect_directory(path, owner)?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)
            .map_err(|_| UnsafeDirectory)?;
        let dir = Self {
            path: path.to_owned(),
            owner,
            chain,
            file,
        };
        dir.recheck()?;
        Ok(dir)
    }
    fn recheck(&self) -> Result<(), DurableSnapshotError> {
        if self.owner != current_owner()
            || inspect_directory(&self.path, self.owner)? != self.chain
            || self.chain.last() != Some(&id(&self.file.metadata().map_err(|_| UnsafeDirectory)?))
        {
            return Err(UnsafeDirectory);
        }
        Ok(())
    }
    fn child(&self, name: &str, flags: i32) -> Result<File, DurableSnapshotError> {
        self.recheck()?;
        // Names are generated from the numeric receipt stamp, not paths.
        if name.is_empty() || name.contains('/') || name == "." || name == ".." {
            return Err(UnsafeFile);
        }
        let name = CString::new(name).map_err(|_| UnsafeFile)?;
        let fd = unsafe {
            libc::openat(
                self.file.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(
                if std::io::Error::last_os_error().kind() == ErrorKind::AlreadyExists {
                    Occupied
                } else {
                    Io
                },
            );
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    fn absent(&self, name: &str) -> Result<(), DurableSnapshotError> {
        match fs::symlink_metadata(self.path.join(name)) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Ok(_) => Err(Occupied),
            Err(_) => Err(Io),
        }
    }
    fn check_file(
        &self,
        name: &str,
        file: &File,
        expected: Option<Identity>,
    ) -> Result<Metadata, DurableSnapshotError> {
        self.recheck()?;
        let meta = file.metadata().map_err(|_| UnsafeFile)?;
        let path = fs::symlink_metadata(self.path.join(name)).map_err(|_| UnsafeFile)?;
        let fact = id(&meta);
        if !meta.is_file()
            || meta.nlink() != 1
            || fact.uid != self.owner.0
            || fact.gid != self.owner.1
            || fact.mode & 0o7777 != 0o600
            || self.chain.last().map(|d| d.dev) != Some(fact.dev)
            || id(&path) != fact
            || expected.is_some_and(|e| e != fact)
        {
            return Err(UnsafeFile);
        }
        Ok(meta)
    }
    fn publish(&self, partial: &str, final_name: &str) -> Result<(), DurableSnapshotError> {
        self.recheck()?;
        let from = CString::new(partial).map_err(|_| UnsafeFile)?;
        let to = CString::new(final_name).map_err(|_| UnsafeFile)?;
        let rc = unsafe {
            libc::renameat2(
                self.file.as_raw_fd(),
                from.as_ptr(),
                self.file.as_raw_fd(),
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if rc != 0 {
            return Err(
                if std::io::Error::last_os_error().kind() == ErrorKind::AlreadyExists {
                    Occupied
                } else {
                    Io
                },
            );
        }
        self.file.sync_all().map_err(|_| Io)?;
        self.recheck()
    }
}
fn no_sidecars(dir: &Directory, name: &str) -> Result<(), DurableSnapshotError> {
    for suffix in ["-wal", "-shm", "-journal"] {
        dir.absent(&format!("{name}{suffix}"))?;
    }
    Ok(())
}
fn file_digest(
    dir: &Directory,
    name: &str,
    expected: Identity,
    bytes: u64,
    sync: bool,
) -> Result<String, DurableSnapshotError> {
    let mut file = dir.child(name, libc::O_RDONLY)?;
    let meta = dir.check_file(name, &file, Some(expected))?;
    if meta.len() != bytes {
        return Err(Readback);
    }
    let mut hash = Sha256::new();
    let mut seen = 0u64;
    let mut buffer = [0u8; 65536];
    loop {
        let n = file.read(&mut buffer).map_err(|_| Io)?;
        if n == 0 {
            break;
        }
        seen = seen.checked_add(n as u64).ok_or(Readback)?;
        if seen > bytes {
            return Err(Readback);
        }
        hash.update(&buffer[..n]);
    }
    if sync {
        file.sync_all().map_err(|_| Io)?;
    }
    if seen != bytes || stable(&dir.check_file(name, &file, Some(expected))?) != stable(&meta) {
        return Err(Readback);
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[path = "private_path_writer_wal_restore.rs"]
mod restore;
pub(super) use restore::restore_closed_stage;

#[cfg(all(feature = "audited-writer-sqlite", feature = "raw-http-transport"))]
#[path = "private_path_writer_activation_receipt.rs"]
mod activation_receipt;
#[cfg(all(feature = "audited-writer-sqlite", feature = "raw-http-transport"))]
pub(super) use activation_receipt::read_activation_intent;

/// The receipt describes a newly copied and checked snapshot, not global
/// recovery or an immutable independent-disk backup. No source path or data.
#[derive(Debug)]
pub(in super::super::super::super::super::super) struct DurableSnapshotCandidate {
    pub(super) bytes: u64,
    pub(super) digest: String,
    backup_name: String,
    receipt_name: String,
}
impl DurableSnapshotCandidate {
    pub(in super::super::super::super::super::super) fn evidence(&self) -> (&str, &str, u64, &str) {
        (
            &self.backup_name,
            &self.receipt_name,
            self.bytes,
            &self.digest,
        )
    }
}

pub(super) fn write_durable_candidate(
    source: &Connection,
    directory: &Path,
    stamp: u64,
    max_bytes: u64,
    mut recheck_source: impl FnMut() -> Result<(), DurableSnapshotError>,
) -> Result<DurableSnapshotCandidate, DurableSnapshotError> {
    recheck_source()?;
    let shape = snapshot_shape(source, max_bytes).map_err(|_| Snapshot)?;
    let bytes = shape.0.checked_mul(shape.1).ok_or(Snapshot)?;
    let dir = Directory::open(directory)?;
    let backup = format!("backup-{stamp}.sqlite3");
    let partial = format!("{backup}.partial");
    let receipt = format!("receipt-{stamp}.json");
    let receipt_partial = format!("{receipt}.partial");
    dir.absent(&backup)?;
    dir.absent(&receipt)?;
    dir.absent(&receipt_partial)?;
    let empty = dir.child(&partial, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
    let created = dir.check_file(&partial, &empty, None)?;
    if created.len() != 0 {
        return Err(UnsafeFile);
    }
    let expected = id(&created);
    // Do not keep a second raw FD open while SQLite owns its lockable file.
    drop(empty);
    no_sidecars(&dir, &partial)?;
    let path = dir.path.join(&partial);
    let mut destination = Connection::open_with_flags_and_vfs(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
        "unix",
    )
    .map_err(|_| Snapshot)?;
    if id(&fs::symlink_metadata(&path).map_err(|_| UnsafeFile)?) != expected {
        return Err(UnsafeFile);
    }
    if copy_snapshot_into(source, &mut destination, max_bytes).map_err(|_| Snapshot)? != shape {
        return Err(Snapshot);
    }
    destination.close().map_err(|_| Snapshot)?;
    no_sidecars(&dir, &partial)?;
    let digest = file_digest(&dir, &partial, expected, bytes, true)?;
    // Reopen the closed copy itself, not another database or supplied bytes.
    let readback = Connection::open_with_flags_and_vfs(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
        "unix",
    )
    .map_err(|_| Readback)?;
    if !readback.is_readonly("main").map_err(|_| Readback)?
        || snapshot_shape(&readback, max_bytes).map_err(|_| Readback)? != shape
    {
        return Err(Readback);
    }
    check_snapshot_integrity(&readback).map_err(|_| Readback)?;
    readback.close().map_err(|_| Readback)?;
    no_sidecars(&dir, &partial)?;
    if file_digest(&dir, &partial, expected, bytes, false)? != digest {
        return Err(Readback);
    }
    // Source descriptor/header/owner remains the same before publishing.
    recheck_source()?;
    dir.publish(&partial, &backup)?;
    if file_digest(&dir, &backup, expected, bytes, false)? != digest {
        return Err(Readback);
    }
    let contents=format!("{{\"version\":1,\"backup\":\"{backup}\",\"backup_sha256\":\"{digest}\",\"bytes\":{bytes},\"page_count\":{},\"page_size\":{},\"quick_check\":[\"ok\"]}}\n",shape.0,shape.1);
    let mut output = dir.child(
        &receipt_partial,
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
    )?;
    let receipt_id = id(&dir.check_file(&receipt_partial, &output, None)?);
    output.write_all(contents.as_bytes()).map_err(|_| Io)?;
    output.sync_all().map_err(|_| Io)?;
    if dir
        .check_file(&receipt_partial, &output, Some(receipt_id))?
        .len()
        != contents.len() as u64
    {
        return Err(Readback);
    }
    drop(output);
    dir.publish(&receipt_partial, &receipt)?;
    let mut confirmed = dir.child(&receipt, libc::O_RDONLY)?;
    let meta = dir.check_file(&receipt, &confirmed, Some(receipt_id))?;
    if meta.len() != contents.len() as u64 {
        return Err(Readback);
    }
    let mut actual = String::new();
    (&mut confirmed)
        .take(contents.len() as u64 + 1)
        .read_to_string(&mut actual)
        .map_err(|_| Readback)?;
    if actual != contents
        || stable(&dir.check_file(&receipt, &confirmed, Some(receipt_id))?) != stable(&meta)
    {
        return Err(Readback);
    }
    Ok(DurableSnapshotCandidate {
        bytes,
        digest,
        backup_name: backup,
        receipt_name: receipt,
    })
}

// The current writer's selected source and actual runtime observation
// remain the only producer. A future admitted release cutover must select
// this destination; arbitrary raw-request directories cannot invoke it.
impl PendingBackupRecovery<'_, '_, '_> {
    pub(in super::super::super::super::super::super) fn write_verified_durable_candidate(
        &self,
        directory: &Path,
    ) -> Result<DurableSnapshotCandidate, DurableSnapshotError> {
        use super::super::super::super::super::super::{
            filesystem_type, local_filesystem, statx_metadata,
        };
        let scope = &self.runtime.plan.busy.scope;
        self.runtime.recheck().map_err(|_| SourceChanged)?;
        let dir = statx_metadata(directory).map_err(|_| UnsafeDirectory)?;
        let fs = filesystem_type(directory).map_err(|_| UnsafeDirectory)?;
        let source = scope.facts.chain.last().ok_or(SourceChanged)?;
        // Necessary separate local mount/device check; not proof that the
        // devices have independent physical failure domains or retention.
        if !local_filesystem(fs)
            || fs == libc::TMPFS_MAGIC as i64
            || dir.stx_mnt_id == source.mount_id
            || (dir.stx_dev_major == libc::major(source.path.device as libc::dev_t)
                && dir.stx_dev_minor == libc::minor(source.path.device as libc::dev_t))
        {
            return Err(UnsafeDirectory);
        }
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Io)?
            .as_nanos();
        let stamp = u64::try_from(stamp).map_err(|_| Io)?;
        write_durable_candidate(
            &scope.connection,
            directory,
            stamp,
            scope.facts.file_size,
            || {
                self.runtime.recheck().map_err(|_| SourceChanged)?;
                let now = statx_metadata(directory).map_err(|_| UnsafeDirectory)?;
                if (
                    now.stx_ino,
                    now.stx_mnt_id,
                    now.stx_dev_major,
                    now.stx_dev_minor,
                ) != (
                    dir.stx_ino,
                    dir.stx_mnt_id,
                    dir.stx_dev_major,
                    dir.stx_dev_minor,
                ) {
                    return Err(UnsafeDirectory);
                }
                Ok(())
            },
        )
    }
}
