//! Separate dormant legacy pathname-backed SQLite writer scope.
//!
//! This deliberately different trust model is only for a reviewed, private
//! deployment with cooperating same-UID processes and trusted root/mount
//! administrators. A mode/metadata recheck cannot defeat a hostile actor
//! with the same UID or mount privileges. No same-descriptor claim is made.
//! The existing held descriptor and read-only startup are never consumed.
//! Restrict to single-thread startup, no pre-existing DB FD, protected
//! ancestors, exact private directory/file modes, local FS and unique mount
//! IDs, and no existing journal/sidecars. No SQL or writer access is exposed.
//! This is not a configured active legacy deployment, valid DB header,
//! journal mode, user principal or migration completion proof.

use super::{
    directory_policy, effective_process, file_policy, inspect_path,
    select_current_process_writer_startup, EffectiveProcess, PathIdentity, SelectedWriterStartup,
    WriterDescriptorError,
};
use rusqlite::{Connection, OpenFlags};
use std::{
    ffi::{CStr, CString, OsString},
    fs,
    io::ErrorKind,
    marker::PhantomData,
    mem::MaybeUninit,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    rc::Rc,
};

#[derive(Debug, Eq, PartialEq)]
pub(super) enum PrivatePathWriterError {
    Selection(WriterDescriptorError),
    ProcessScopeUnproved,
    ProcessIdentityChanged,
    ProcessNotSingleThreaded,
    ProcIdentityUnproved,
    PriorDatabaseDescriptor,
    UnexpectedDatabaseDescriptorCount,
    UnexpectedDatabaseDescriptorFlags,
    DatabaseDescriptorChanged,
    PathUnavailable,
    UnsafePath,
    MountUnavailable,
    UntrustedFilesystem,
    SidecarPresent,
    PathChanged,
    SQLiteUnavailable,
    OpenedPathMismatch,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PathWriterBlocker {
    MissingSameDescriptorProof,
    MissingJournalModeProof,
    MissingDatabaseHeaderProof,
    MissingOwnerBootstrapProof,
    MissingWritableMigrationAndActivationProof,
}

#[derive(Debug, Eq, PartialEq)]
struct MountPathIdentity {
    path: PathIdentity,
    mount_id: u64,
    filesystem: i64,
}
#[derive(Debug, Eq, PartialEq)]
struct PrivatePathFacts {
    chain: Vec<MountPathIdentity>,
    file_size: u64,
    file_links: u32,
}

/// Opaque path-scoped connection; no accessor, migration or effect method.
/// A private child may retain existing-owner metadata, never a principal. Actual SQLite journaling and owner/writer admission remain
/// separate. Dropping closes only the SQLite-owned connection.
pub(super) struct PrivateDeploymentPathWriter {
    connection: Connection,
    selected: SelectedWriterStartup,
    facts: PrivatePathFacts,
    proc_mount: u64,
    retained_main: RetainedDatabaseDescriptor,
    // Never hand the private single-thread path-open candidate to another thread.
    _not_send_or_sync: PhantomData<Rc<()>>,
}

fn c_path(path: &Path) -> Result<CString, PrivatePathWriterError> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| PrivatePathWriterError::UnsafePath)
}

/// Metadata-only Linux statx, not a DB FD open. Require the modern unique
/// mount ID mask and all fields actually used; never fall back to a
/// reusable mount ID or an unsupported kernel/libc/filesystem assumption.
fn statx_metadata(path: &Path) -> Result<libc::statx, PrivatePathWriterError> {
    let path = c_path(path)?;
    statx_metadata_at(
        libc::AT_FDCWD,
        &path,
        libc::AT_SYMLINK_NOFOLLOW | libc::AT_NO_AUTOMOUNT,
    )
}

fn statx_metadata_at(
    fd: i32,
    path: &CStr,
    flags: i32,
) -> Result<libc::statx, PrivatePathWriterError> {
    use PrivatePathWriterError::*;
    let required = libc::STATX_TYPE
        | libc::STATX_MODE
        | libc::STATX_NLINK
        | libc::STATX_UID
        | libc::STATX_GID
        | libc::STATX_INO
        | libc::STATX_SIZE
        | libc::STATX_MNT_ID_UNIQUE;
    let mut result = MaybeUninit::<libc::statx>::zeroed();
    // SAFETY: path is a NUL-terminated CStr, result points to writable
    // storage of the documented libc statx type. No file is opened here.
    // The fd form uses AT_EMPTY_PATH on an existing observed descriptor.
    let rc = unsafe { libc::statx(fd, path.as_ptr(), flags, required, result.as_mut_ptr()) };
    if rc != 0 {
        return Err(MountUnavailable);
    }
    // SAFETY: successful statx initialized its result; required mask checked.
    let facts = unsafe { result.assume_init() };
    if facts.stx_mask & required != required || facts.stx_mnt_id == 0 {
        return Err(MountUnavailable);
    }
    Ok(facts)
}

fn filesystem_observation(path: &Path) -> Result<(i64, bool), PrivatePathWriterError> {
    let before = statx_metadata(path)?;
    let cpath = c_path(path)?;
    let mut result = MaybeUninit::<libc::statfs>::zeroed();
    let mut flags = MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: C-compatible path and writable result structs, metadata only.
    if unsafe { libc::statfs(cpath.as_ptr(), result.as_mut_ptr()) } != 0
        || unsafe { libc::statvfs(cpath.as_ptr(), flags.as_mut_ptr()) } != 0
    {
        return Err(PrivatePathWriterError::MountUnavailable);
    }
    // SAFETY: successful calls initialized their results. Linux libc's statfs
    // lacks an accessible flags field; statvfs supplies the actual ST_RDONLY.
    let facts = unsafe { result.assume_init() };
    let flags = unsafe { flags.assume_init() };
    let after = statx_metadata(path)?;
    if (before.stx_mnt_id, before.stx_dev_major, before.stx_dev_minor, before.stx_ino)
        != (after.stx_mnt_id, after.stx_dev_major, after.stx_dev_minor, after.stx_ino)
    {
        return Err(PrivatePathWriterError::PathChanged);
    }
    Ok((facts.f_type as i64, flags.f_flag & libc::ST_RDONLY != 0))
}

fn filesystem_type(path: &Path) -> Result<i64, PrivatePathWriterError> {
    filesystem_observation(path).map(|facts| facts.0)
}

fn local_filesystem(ty: i64) -> bool {
    [
        libc::EXT4_SUPER_MAGIC as i64,
        libc::XFS_SUPER_MAGIC as i64,
        libc::BTRFS_SUPER_MAGIC as i64,
        libc::TMPFS_MAGIC as i64,
    ]
    .contains(&ty)
}

// The selected immutable container image can supply read-only root-owned
// overlay ancestors. The actual SQLite directory and main file still need
// the reviewed same local writable filesystem and mount, never overlay.
fn writer_path_filesystem(
    ty: i64,
    read_only: bool,
    strict_ancestor: bool,
    uid: u32,
    mode: u32,
) -> bool {
    local_filesystem(ty)
        || (ty == libc::OVERLAYFS_SUPER_MAGIC as i64
            && read_only
            && strict_ancestor
            && uid == 0
            && mode & 0o022 == 0)
}

fn same_metadata(path: &PathIdentity, stat: &libc::statx) -> bool {
    path.inode == stat.stx_ino
        && path.mode == u32::from(stat.stx_mode)
        && path.uid == stat.stx_uid
        && path.gid == stat.stx_gid
        && libc::major(path.device as libc::dev_t) == stat.stx_dev_major
        && libc::minor(path.device as libc::dev_t) == stat.stx_dev_minor
}

fn ensure_no_sidecars(path: &Path) -> Result<(), PrivatePathWriterError> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = OsString::from(path.as_os_str());
        name.push(suffix);
        match fs::symlink_metadata(PathBuf::from(name)) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Ok(_) => return Err(PrivatePathWriterError::SidecarPresent),
            Err(_) => return Err(PrivatePathWriterError::PathUnavailable),
        }
    }
    Ok(())
}

fn inspect_private_main(
    selected: &SelectedWriterStartup,
) -> Result<PrivatePathFacts, PrivatePathWriterError> {
    use PrivatePathWriterError::*;
    let paths = inspect_path(&selected.absolute).map_err(|_| UnsafePath)?;
    if paths.len() < 3 {
        return Err(UnsafePath);
    }
    let final_index = paths.len() - 1;
    let parent = &paths[final_index - 1];
    let file = &paths[final_index];
    // Preserve the existing protected-ancestor and file checks, but the
    // path-backed contract is strictly narrower than held-FD custody.
    if !paths[..final_index]
        .iter()
        .all(|p| directory_policy(p, selected.owner))
        || parent.uid != selected.owner.uid
        || parent.gid != selected.owner.gid
        || parent.mode & 0o7777 != 0o700
        || !file_policy(file, selected.owner)
        || file.mode & 0o7777 != 0o600
    {
        return Err(UnsafePath);
    }
    let mut chain = Vec::new();
    let mut prefix = PathBuf::new();
    let mut file_size = 0;
    let mut file_links = 0;
    for (index, (component, path)) in selected.absolute.components().zip(paths).enumerate() {
        prefix.push(component.as_os_str());
        let stat = statx_metadata(&prefix)?;
        if !same_metadata(&path, &stat) {
            return Err(PathChanged);
        }
        let (filesystem, read_only) = filesystem_observation(&prefix)?;
        if !writer_path_filesystem(
            filesystem,
            read_only,
            index < final_index - 1,
            path.uid,
            path.mode,
        ) {
            return Err(UntrustedFilesystem);
        }
        if index == final_index {
            file_size = stat.stx_size;
            file_links = stat.stx_nlink;
        }
        chain.push(MountPathIdentity {
            path,
            mount_id: stat.stx_mnt_id,
            filesystem,
        });
    }
    if chain.len() != final_index + 1
        || file_size == 0
        || file_links != 1
        || chain[final_index - 1].mount_id != chain[final_index].mount_id
    {
        return Err(UnsafePath);
    }
    Ok(PrivatePathFacts {
        chain,
        file_size,
        file_links,
    })
}

fn inspect_private_path(
    selected: &SelectedWriterStartup,
) -> Result<PrivatePathFacts, PrivatePathWriterError> {
    let facts = inspect_private_main(selected)?;
    ensure_no_sidecars(&selected.absolute)?;
    Ok(facts)
}

// Verify own procfs identity and protected process facts. No fd target is
// opened: stat metadata of the existing proc entries is sufficient to
// reject pre-existing DB descriptors in this single-thread startup scope.
fn validate_proc_paths() -> Result<u64, PrivatePathWriterError> {
    use PrivatePathWriterError::*;
    let root = Path::new("/proc");
    let mount = statx_metadata(root)?.stx_mnt_id;
    if filesystem_type(root)? != libc::PROC_SUPER_MAGIC as i64 {
        return Err(ProcIdentityUnproved);
    }
    let pid = std::process::id().to_string();
    if fs::read_link("/proc/self").map_err(|_| ProcIdentityUnproved)? != Path::new(&pid) {
        return Err(ProcIdentityUnproved);
    }
    for path in ["/proc/self/task", "/proc/self/fd", "/proc/self/status"] {
        let path = Path::new(path);
        if statx_metadata(path)?.stx_mnt_id != mount
            || filesystem_type(path)? != libc::PROC_SUPER_MAGIC as i64
        {
            return Err(ProcIdentityUnproved);
        }
    }
    Ok(mount)
}

fn verify_status(status: &str, owner: EffectiveProcess) -> bool {
    // All four UID/GID values include filesystem identity, plus process
    // capabilities that would otherwise undermine the private-UID model.
    let mut seen = [false; 6];
    for line in status.lines() {
        let Some((key, raw)) = line.split_once(':') else {
            continue;
        };
        let (index, ok) = match key {
            "Uid" => (0, exact_ids(raw, owner.uid)),
            "Gid" => (1, exact_ids(raw, owner.gid)),
            "CapInh" => (2, u64::from_str_radix(raw.trim(), 16) == Ok(0)),
            "CapPrm" => (3, u64::from_str_radix(raw.trim(), 16) == Ok(0)),
            "CapEff" => (4, u64::from_str_radix(raw.trim(), 16) == Ok(0)),
            "CapAmb" => (5, u64::from_str_radix(raw.trim(), 16) == Ok(0)),
            _ => continue,
        };
        if !ok || seen[index] {
            return false;
        }
        seen[index] = true;
    }
    seen.into_iter().all(|value| value)
}

fn exact_ids(raw: &str, want: u32) -> bool {
    let values = raw
        .split_ascii_whitespace()
        .map(str::parse::<u32>)
        .collect::<Result<Vec<_>, _>>();
    values.is_ok_and(|values| values == [want; 4])
}

fn validate_process(owner: EffectiveProcess) -> Result<u64, PrivatePathWriterError> {
    use PrivatePathWriterError::*;
    if owner.uid == 0 || effective_process() != owner {
        return Err(ProcessIdentityChanged);
    }
    let (mut real_uid, mut effective_uid, mut saved_uid) = (0, 0, 0);
    let (mut real_gid, mut effective_gid, mut saved_gid) = (0, 0, 0);
    // SAFETY: libc fills three valid writable same-process ID fields.
    if unsafe { libc::getresuid(&mut real_uid, &mut effective_uid, &mut saved_uid) } != 0
        || unsafe { libc::getresgid(&mut real_gid, &mut effective_gid, &mut saved_gid) } != 0
        || [real_uid, effective_uid, saved_uid] != [owner.uid; 3]
        || [real_gid, effective_gid, saved_gid] != [owner.gid; 3]
    {
        return Err(ProcessScopeUnproved);
    }
    let mount = validate_proc_paths()?;
    let status = fs::read_to_string("/proc/self/status").map_err(|_| ProcIdentityUnproved)?;
    if !verify_status(&status, owner) {
        return Err(ProcessScopeUnproved);
    }
    let mut tasks = fs::read_dir("/proc/self/task").map_err(|_| ProcIdentityUnproved)?;
    let main = tasks
        .next()
        .ok_or(ProcessNotSingleThreaded)?
        .map_err(|_| ProcIdentityUnproved)?;
    if main.file_name() != OsString::from(std::process::id().to_string()) || tasks.next().is_some()
    {
        return Err(ProcessNotSingleThreaded);
    }
    Ok(mount)
}

fn matching_inode_descriptors(file: &PathIdentity) -> Result<Vec<i32>, PrivatePathWriterError> {
    use PrivatePathWriterError::*;
    let mut matching = Vec::new();
    for entry in fs::read_dir("/proc/self/fd").map_err(|_| ProcIdentityUnproved)? {
        let entry = entry.map_err(|_| ProcIdentityUnproved)?;
        // metadata follows the proc fd link to stat its existing target;
        // it does not acquire or close another DB descriptor.
        let metadata = fs::metadata(entry.path()).map_err(|_| ProcIdentityUnproved)?;
        if metadata.dev() == file.device && metadata.ino() == file.inode {
            let number = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<i32>().ok())
                .filter(|n| *n >= 0)
                .ok_or(ProcIdentityUnproved)?;
            matching.push(number);
        }
    }
    Ok(matching)
}

/// Opaque refusal evidence retained by the private path writer. This names
/// the actual unique matching current OS descriptor, not a handle exposed to
/// callers. A descriptor number can be recycled, even for the same inode:
/// this is not proof of an enduring open-file description or of the linkage
/// from SQLite's internal sqlite3_file to a specific numeric fd.
#[derive(Debug, Eq, PartialEq)]
struct RetainedDatabaseDescriptor {
    number: i32,
    status_flags: i32,
    descriptor_flags: i32,
}

fn observe_main_database_descriptor(
    facts: &PrivatePathFacts,
) -> Result<RetainedDatabaseDescriptor, PrivatePathWriterError> {
    use PrivatePathWriterError::*;
    let selected = facts.chain.last().ok_or(UnsafePath)?;
    let matching = matching_inode_descriptors(&selected.path)?;
    let [number] = matching.as_slice() else {
        return Err(UnexpectedDatabaseDescriptorCount);
    };
    observe_database_role_descriptor(facts, *number, libc::O_RDWR)
}

fn observe_database_role_descriptor(
    facts: &PrivatePathFacts,
    number: i32,
    access: i32,
) -> Result<RetainedDatabaseDescriptor, PrivatePathWriterError> {
    use PrivatePathWriterError::*;
    let selected = facts.chain.last().ok_or(UnsafePath)?;
    let check_stat = || -> Result<(), PrivatePathWriterError> {
        // AT_EMPTY_PATH observes the exact existing numeric descriptor.
        // Unlike the reusable mount ID exposed by proc fdinfo, demand the
        // same unique statx mount ID as the deployment-selected path.
        let empty = CStr::from_bytes_with_nul(b"\0").expect("fixed empty C string");
        let actual = statx_metadata_at(number, empty, libc::AT_EMPTY_PATH | libc::AT_NO_AUTOMOUNT)?;
        if !same_metadata(&selected.path, &actual)
            || actual.stx_mnt_id != selected.mount_id
            || actual.stx_size != facts.file_size
            || actual.stx_nlink != facts.file_links
        {
            return Err(DatabaseDescriptorChanged);
        }
        Ok(())
    };
    check_stat()?;
    // SAFETY: F_GETFL and F_GETFD are metadata-only fcntl requests on the
    // validated live descriptor. No duplication, mutation, adoption or
    // close; avoid interfering with SQLite's Unix POSIX file locks.
    let (status_flags, descriptor_flags) = unsafe {
        (
            libc::fcntl(number, libc::F_GETFL),
            libc::fcntl(number, libc::F_GETFD),
        )
    };
    if status_flags < 0
        || status_flags & libc::O_ACCMODE != access
        || status_flags & (libc::O_APPEND | libc::O_PATH) != 0
        || descriptor_flags != libc::FD_CLOEXEC
    {
        return Err(UnexpectedDatabaseDescriptorFlags);
    }
    check_stat()?;
    Ok(RetainedDatabaseDescriptor {
        number,
        status_flags,
        descriptor_flags,
    })
}

fn reselect_same(selected: &SelectedWriterStartup) -> Result<(), PrivatePathWriterError> {
    let current =
        select_current_process_writer_startup().map_err(PrivatePathWriterError::Selection)?;
    if current.absolute != selected.absolute || current.owner != selected.owner {
        return Err(PrivatePathWriterError::PathChanged);
    }
    Ok(())
}

/// Explicit dormant private-deployment path source. This does not select
/// or activate the writer in the existing default startup. The future
/// reviewed caller must own the stated private-deployment trust model.
pub(super) fn open_current_private_deployment_writer(
) -> Result<PrivateDeploymentPathWriter, PrivatePathWriterError> {
    use PrivatePathWriterError::*;
    let current_owner = effective_process();
    let proc_mount = validate_process(current_owner)?;
    let selected = select_current_process_writer_startup().map_err(Selection)?;
    if selected.owner != current_owner {
        return Err(ProcessIdentityChanged);
    }
    let facts = inspect_private_path(&selected)?;
    let file = &facts.chain.last().ok_or(UnsafePath)?.path;
    if !matching_inode_descriptors(file)?.is_empty() {
        return Err(PriorDatabaseDescriptor);
    }
    reselect_same(&selected)?;
    if rusqlite::version_number() < 3_031_000 {
        return Err(SQLiteUnavailable);
    }
    // Exactly one normal Unix VFS existing-file open, no fallback and no
    // extra main-file descriptor. This is path-scope only; SQLite may not
    // have inspected the DB header or actual journal mode at this point.
    let connection = Connection::open_with_flags_and_vfs(
        &selected.absolute,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW
            | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
        "unix",
    )
    .map_err(|_| SQLiteUnavailable)?;
    let retained_main = observe_main_database_descriptor(&facts)?;
    let scoped = PrivateDeploymentPathWriter {
        connection,
        selected,
        facts,
        proc_mount,
        retained_main,
        _not_send_or_sync: PhantomData,
    };
    scoped.recheck_path_scope()?;
    Ok(scoped)
}

impl PrivateDeploymentPathWriter {
    /// Preserve the same path trust conditions before/after the normal open.
    /// Reobserve the exact same current matching descriptor metadata and
    /// number. This is a refusal guard, not an enduring open-description
    /// identity or a verified SQLite descriptor accessor. The original
    /// private path/process constraints remain necessary.
    pub(super) fn recheck_path_scope(&self) -> Result<(), PrivatePathWriterError> {
        use PrivatePathWriterError::*;
        if validate_process(self.selected.owner)? != self.proc_mount {
            return Err(PathChanged);
        }
        reselect_same(&self.selected)?;
        if inspect_private_path(&self.selected)? != self.facts {
            return Err(PathChanged);
        }
        if self
            .connection
            .is_readonly("main")
            .map_err(|_| SQLiteUnavailable)?
            || self.connection.path() != self.selected.absolute.to_str()
        {
            return Err(OpenedPathMismatch);
        }
        if observe_main_database_descriptor(&self.facts)? != self.retained_main {
            return Err(DatabaseDescriptorChanged);
        }
        Ok(())
    }

    pub(super) fn missing(&self) -> [PathWriterBlocker; 5] {
        [
            PathWriterBlocker::MissingSameDescriptorProof,
            PathWriterBlocker::MissingJournalModeProof,
            PathWriterBlocker::MissingDatabaseHeaderProof,
            PathWriterBlocker::MissingOwnerBootstrapProof,
            PathWriterBlocker::MissingWritableMigrationAndActivationProof,
        ]
    }
}

#[path = "private_path_writer_owner.rs"]
#[allow(dead_code)]
mod owner_preflight;
#[cfg(feature = "audited-writer-sqlite")]
pub(crate) use owner_preflight::audited_writer_sqlite_compiled_check;

#[cfg(test)]
#[path = "private_path_writer_tests.rs"]
mod tests;

#[cfg(feature = "audited-writer-sqlite")]
pub(crate) use owner_preflight::rehearse_restored_writer_stage;

#[cfg(all(feature = "audited-writer-sqlite", feature = "raw-http-transport"))]
pub(crate) use owner_preflight::{activate_restored_writer_stage, ActivatedPrimaryStage};
