//! Dedicated dormant existing-file descriptor custody for a future writer.
//! Select only the existing deployment DB path. This is OS-level access and
//! descriptor identity, not a UserIO principal, SQLite connection, migration,
//! authorized runtime activation or a reason to reuse a readonly witness.
use super::{absolute_selection, inspect_path, PathIdentity};
use std::{
    ffi::{CString, OsStr, OsString},
    fs::{self, File, Metadata, OpenOptions},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Component, PathBuf},
};
use userio_core::read_startup_paths::{ReadStartupPathError, ReadStartupPaths};

#[derive(Debug, Eq, PartialEq)]
pub(super) enum WriterDescriptorError {
    Selection(ReadStartupPathError),
    PrivilegedProcessUnproved,
    ProcessIdentityChanged,
    UnsafePath,
    PathUnavailable,
    OwnershipUnproved,
    AccessUnavailable,
    DescriptorMismatch,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct EffectiveProcess {
    uid: u32,
    gid: u32,
}

fn effective_process() -> EffectiveProcess {
    // SAFETY: these POSIX queries require no arguments or buffers and return
    // the kernel's current effective process IDs, not request-supplied values.
    EffectiveProcess {
        uid: unsafe { libc::geteuid() },
        gid: unsafe { libc::getegid() },
    }
}

/// Dedicated selected writer candidate; no conversion from an opened
/// read-only runtime, raw request path, principal or external owner assertion.
pub(super) struct SelectedWriterStartup {
    absolute: PathBuf,
    owner: EffectiveProcess,
}

fn select_writer(
    value: Option<OsString>,
    cwd: Option<PathBuf>,
    owner: EffectiveProcess,
) -> Result<SelectedWriterStartup, WriterDescriptorError> {
    use WriterDescriptorError::*;
    // A privileged process is not evidence that an unprivileged deployed
    // writer was selected. Such a deployment needs its own reviewed contract.
    if owner.uid == 0 {
        return Err(PrivilegedProcessUnproved);
    }
    let text = value
        .map(|value| {
            value
                .into_string()
                .map_err(|_| Selection(ReadStartupPathError::InvalidDatabasePath))
        })
        .transpose()?;
    // Share only the exact existing legacy required/strip/bounds syntax.
    // The optional readonly release path is not a writer selection or proof.
    let parsed = ReadStartupPaths::parse(text.as_deref(), None).map_err(Selection)?;
    let path = parsed.database_path();
    if path
        .to_str()
        .is_none_or(|value| value == ":memory:" || value.starts_with("file:"))
    {
        return Err(UnsafePath);
    }
    let absolute = absolute_selection(path, cwd.as_deref()).map_err(|_| UnsafePath)?;
    Ok(SelectedWriterStartup { absolute, owner })
}

/// Actual process configuration source for future explicitly selected writer
/// phase only. Default/native bootstrap never invokes it. Select no release
/// metadata, credentials, owner seed, provider configuration or other env.
pub(super) fn select_current_process_writer_startup(
) -> Result<SelectedWriterStartup, WriterDescriptorError> {
    select_writer(
        std::env::var_os("USERIO_DB_PATH"),
        std::env::current_dir().ok(),
        effective_process(),
    )
}

fn directory_policy(fact: &PathIdentity, owner: EffectiveProcess) -> bool {
    // Root-owned sticky shared directories (e.g. /tmp) may contain a
    // privately owned child, but each next descriptor is independently
    // owner/identity checked. Other group/world-writable ancestry is refused.
    let trusted_owner = fact.uid == 0 || fact.uid == owner.uid;
    let protected = fact.mode & 0o022 == 0 || (fact.uid == 0 && fact.mode & 0o1000 != 0);
    trusted_owner && protected
}

fn file_policy(fact: &PathIdentity, owner: EffectiveProcess) -> bool {
    fact.uid == owner.uid
        && fact.gid == owner.gid
        && fact.mode & 0o600 == 0o600
        && fact.mode & 0o022 == 0
}

fn identity(meta: &Metadata) -> PathIdentity {
    PathIdentity {
        device: meta.dev(),
        inode: meta.ino(),
        mode: meta.mode(),
        uid: meta.uid(),
        gid: meta.gid(),
    }
}

fn open_component(
    parent: &File,
    component: &OsStr,
    flags: i32,
) -> Result<File, WriterDescriptorError> {
    use WriterDescriptorError::*;
    let bytes = component.as_bytes();
    if bytes.is_empty() || bytes.contains(&b'/') || bytes == b"." || bytes == b".." {
        return Err(UnsafePath);
    }
    let name = CString::new(bytes).map_err(|_| UnsafePath)?;
    // SAFETY: parent is an owned valid directory descriptor, name is a
    // single NUL-terminated validated component, flags never create a file.
    // This is the ordinary kernel permission check, not an ACL workaround.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(AccessUnavailable);
    }
    // SAFETY: successful openat returns a fresh owned descriptor, consumed
    // exactly once by OwnedFd and then File. All errors drop owned handles.
    Ok(File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
}

/// An actual OS-opened, existing regular file descriptor and full directory
/// chain, privately held without any read/write/FD getter or SQLite opener.
/// SQLite's current pathname-based VFS cannot yet consume this descriptor
/// as an exact same-file writer or prove its journal/WAL sidecar custody.
pub(super) struct WriterDescriptorCustody {
    selected: SelectedWriterStartup,
    chain: Vec<PathIdentity>,
    directories: Vec<File>,
    descriptor: File,
}

impl SelectedWriterStartup {
    /// Dormant existing-file open only, no creation, truncation, read/write,
    /// migration or SQLite connection. Each pathname component is opened
    /// relative to an owned directory with no symlink traversal.
    pub(super) fn open_writer_descriptor(
        self,
    ) -> Result<WriterDescriptorCustody, WriterDescriptorError> {
        use WriterDescriptorError::*;
        if effective_process() != self.owner {
            return Err(ProcessIdentityChanged);
        }
        let chain = inspect_path(&self.absolute).map_err(|_| PathUnavailable)?;
        let last = chain
            .len()
            .checked_sub(1)
            .filter(|n| *n > 0)
            .ok_or(UnsafePath)?;
        if !chain[..last]
            .iter()
            .all(|fact| directory_policy(fact, self.owner))
            || !file_policy(&chain[last], self.owner)
        {
            return Err(OwnershipUnproved);
        }
        let root = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open("/")
            .map_err(|_| AccessUnavailable)?;
        let root_meta = root.metadata().map_err(|_| DescriptorMismatch)?;
        if !root_meta.is_dir() || identity(&root_meta) != chain[0] {
            return Err(DescriptorMismatch);
        }
        let mut directories = vec![root];
        let mut file = None;
        for (index, component) in self.absolute.components().enumerate().skip(1) {
            let Component::Normal(name) = component else {
                return Err(UnsafePath);
            };
            let final_component = index == last;
            let flags = libc::O_CLOEXEC
                | libc::O_NOFOLLOW
                | if final_component {
                    // Nonblocking prevents a substituted special file from
                    // hanging. Preflight requires regular file and trusted
                    // directory ownership; post-open exact descriptor is checked.
                    libc::O_RDWR | libc::O_NONBLOCK
                } else {
                    libc::O_RDONLY | libc::O_DIRECTORY
                };
            let descriptor =
                open_component(directories.last().ok_or(DescriptorMismatch)?, name, flags)?;
            let meta = descriptor.metadata().map_err(|_| DescriptorMismatch)?;
            if chain.get(index) != Some(&identity(&meta)) {
                return Err(DescriptorMismatch);
            }
            if final_component {
                if !meta.is_file()
                    || meta.nlink() != 1
                    || !file_policy(&identity(&meta), self.owner)
                {
                    return Err(OwnershipUnproved);
                }
                file = Some(descriptor);
            } else {
                if !meta.is_dir() || !directory_policy(&identity(&meta), self.owner) {
                    return Err(OwnershipUnproved);
                }
                directories.push(descriptor);
            }
        }
        let custody = WriterDescriptorCustody {
            selected: self,
            chain,
            directories,
            descriptor: file.ok_or(DescriptorMismatch)?,
        };
        custody.recheck()?;
        Ok(custody)
    }
}

impl WriterDescriptorCustody {
    /// Reobserve descriptors and exact selected pathname only. This returns
    /// no writable connection, file handle, pathname, owner claim or grant.
    pub(super) fn recheck(&self) -> Result<(), WriterDescriptorError> {
        use WriterDescriptorError::*;
        if effective_process() != self.selected.owner {
            return Err(ProcessIdentityChanged);
        }
        if inspect_path(&self.selected.absolute).map_err(|_| PathUnavailable)? != self.chain
            || self.directories.len() + 1 != self.chain.len()
        {
            return Err(DescriptorMismatch);
        }
        for (directory, fact) in self.directories.iter().zip(&self.chain) {
            let meta = directory.metadata().map_err(|_| DescriptorMismatch)?;
            if !meta.is_dir()
                || identity(&meta) != *fact
                || !directory_policy(fact, self.selected.owner)
            {
                return Err(DescriptorMismatch);
            }
        }
        let meta = self.descriptor.metadata().map_err(|_| DescriptorMismatch)?;
        if !meta.is_file()
            || meta.nlink() != 1
            || self.chain.last() != Some(&identity(&meta))
            || !file_policy(&identity(&meta), self.selected.owner)
        {
            return Err(DescriptorMismatch);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "writer_startup_descriptor_tests.rs"]
mod tests;

// Separate dormant Linux private path-scope constructor, never descriptor adoption.
#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    any(target_env = "gnu", target_env = "musl")
))]
#[path = "private_path_writer.rs"]
mod private_path_writer;
#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    any(target_env = "gnu", target_env = "musl"),
    feature = "audited-writer-sqlite"
))]
pub(crate) use private_path_writer::audited_writer_sqlite_compiled_check;

// Scoped only by the private retained staged WAL transaction. The token is
// the actual SQLite handle of that already held transaction, never a path.
std::thread_local! {
    static STAGED_MIGRATION_HANDLE: std::cell::Cell<Option<(usize, bool)>> = const { std::cell::Cell::new(None) };
}
struct StagedMigrationScope(std::marker::PhantomData<std::rc::Rc<()>>);
impl Drop for StagedMigrationScope {
    fn drop(&mut self) {
        STAGED_MIGRATION_HANDLE.with(|slot| slot.set(None));
    }
}
fn begin_staged_migration(tx: &rusqlite::Transaction<'_>) -> Option<StagedMigrationScope> {
    if tx.is_autocommit() {
        return None;
    }
    let handle = unsafe { tx.handle() } as usize;
    STAGED_MIGRATION_HANDLE.with(|slot| {
        if slot.get().is_some() {
            return None;
        }
        slot.set(Some((handle, false)));
        Some(StagedMigrationScope(std::marker::PhantomData))
    })
}
impl StagedMigrationScope {
    fn mark_scalar_owned(&self, db: &rusqlite::Connection) -> bool {
        if db.is_autocommit() {
            return false;
        }
        let handle = unsafe { db.handle() } as usize;
        STAGED_MIGRATION_HANDLE.with(|slot| {
            if slot.get() != Some((handle, false)) {
                return false;
            }
            slot.set(Some((handle, true)));
            true
        })
    }
}
pub(crate) fn migration_stage_scalar_owned(db: &rusqlite::Connection) -> bool {
    !db.is_autocommit()
        && STAGED_MIGRATION_HANDLE
            .with(|slot| slot.get() == Some((unsafe { db.handle() } as usize, true)))
}
pub(crate) fn migration_stage_file_matches(db: &rusqlite::Connection) -> bool {
    if db.is_autocommit()
        || !STAGED_MIGRATION_HANDLE.with(|slot| {
            slot.get()
                .is_some_and(|(handle, _)| handle == unsafe { db.handle() } as usize)
        })
    {
        return false;
    }
    main_or_empty_temp(db)
}

fn main_or_empty_temp(db: &rusqlite::Connection) -> bool {
    // A selected stage may have SQLite's internal empty TEMP after ALTER
    // TABLE. Never allow an attachment or user-defined TEMP object.
    let check = || -> rusqlite::Result<bool> {
        let mut statement = db.prepare("PRAGMA database_list")?;
        let mut rows = statement.query([])?;
        let Some(main) = rows.next()? else {
            return Ok(false);
        };
        if main.get::<_, String>(1)? != "main" || main.get::<_, String>(2)?.is_empty() {
            return Ok(false);
        }
        if let Some(temp) = rows.next()? {
            if temp.get::<_, String>(1)? != "temp"
                || !temp.get::<_, String>(2)?.is_empty()
                || rows.next()?.is_some()
            {
                return Ok(false);
            }
            return db.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM temp.sqlite_schema)",
                [],
                |r| r.get(0),
            );
        }
        Ok(true)
    };
    check().unwrap_or(false)
}

#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    any(target_env = "gnu", target_env = "musl"),
    feature = "audited-writer-sqlite"
))]
pub(crate) use private_path_writer::rehearse_restored_writer_stage;

#[cfg(all(
    target_os = "linux", target_pointer_width = "64", any(target_env = "gnu", target_env = "musl"),
    feature = "audited-writer-sqlite", feature = "raw-http-transport"
))]
pub(crate) use private_path_writer::{activate_restored_writer_stage, ActivatedPrimaryStage};
