//! Dormant protected token-file custody for the exact retained configured
//! owner/account/unique registry entry. docs/connector-contract-v1.md specifies
//! operator-controlled USERIO_CONNECTORS_V1 and administrator-owned token files
//! read per request. No caller path, invented registry grant, dispatch, token
//! getter, Debug, serialization, or live runtime call. A generic JSON snapshot
//! without actual fixed process source remains MissingBinding.
use super::{RegistryEntryError, RetainedRegistryEntry};
use std::{
    ffi::{CString, OsStr},
    fs::{self, File, Metadata, OpenOptions},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
        },
    },
    path::{Component, Path, PathBuf},
};

const MAX_TOKEN_BYTES: u64 = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TokenCustodyError {
    MissingBinding,
    Entry(RegistryEntryError),
    AmbiguousReference,
    UnsafePath,
    PrivilegedProcessUnproved,
    ProcessIdentityChanged,
    PathUnavailable,
    OwnershipUnproved,
    DescriptorMismatch,
    ReadUnavailable,
    InvalidToken,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct ProcessIdentity {
    uid: u32,
    gid: u32,
}
fn current_process() -> ProcessIdentity {
    // SAFETY: POSIX identity queries have no buffers or caller-controlled args.
    ProcessIdentity {
        uid: unsafe { libc::geteuid() },
        gid: unsafe { libc::getegid() },
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Identity {
    device: u64,
    inode: u64,
    mode: u32,
    uid: u32,
    gid: u32,
}
fn identity(meta: &Metadata) -> Identity {
    Identity {
        device: meta.dev(),
        inode: meta.ino(),
        mode: meta.mode(),
        uid: meta.uid(),
        gid: meta.gid(),
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct FileSnapshot {
    identity: Identity,
    links: u64,
    len: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
}

fn directory_identity(
    meta: &Metadata,
    process: ProcessIdentity,
) -> Result<Identity, TokenCustodyError> {
    let fact = identity(meta);
    // Existing strict writer directory policy: only root or euid owner.
    // Root-owned sticky shared directories are accepted only with every
    // following component independently opened and checked.
    let protected = fact.mode & 0o022 == 0 || (fact.uid == 0 && fact.mode & 0o1000 != 0);
    if !meta.is_dir() || !(fact.uid == 0 || fact.uid == process.uid) || !protected {
        return Err(TokenCustodyError::OwnershipUnproved);
    }
    Ok(fact)
}

fn file_snapshot(
    meta: &Metadata,
    process: ProcessIdentity,
) -> Result<FileSnapshot, TokenCustodyError> {
    let fact = identity(meta);
    if !meta.is_file()
        || meta.nlink() != 1
        || fact.uid != process.uid
        || fact.gid != process.gid
        || !matches!(fact.mode & 0o7777, 0o400 | 0o600)
        || meta.len() == 0
        || meta.len() > MAX_TOKEN_BYTES
    {
        return Err(TokenCustodyError::OwnershipUnproved);
    }
    Ok(FileSnapshot {
        identity: fact,
        links: meta.nlink(),
        len: meta.len(),
        mtime: meta.mtime(),
        mtime_nsec: meta.mtime_nsec(),
        ctime: meta.ctime(),
        ctime_nsec: meta.ctime_nsec(),
    })
}

#[derive(PartialEq, Eq)]
struct Chain {
    directories: Vec<Identity>,
    file: FileSnapshot,
}

/// Exact absolute lexical path only, never relative CWD, canonicalization,
/// alias normalization, arbitrary request path, or directory traversal.
fn protected_path(raw: &str) -> Result<&Path, TokenCustodyError> {
    let rest = raw.strip_prefix('/').ok_or(TokenCustodyError::UnsafePath)?;
    if rest.is_empty()
        || raw.chars().any(char::is_control)
        || rest
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(TokenCustodyError::UnsafePath);
    }
    Ok(Path::new(raw))
}

fn inspect_path(path: &Path, process: ProcessIdentity) -> Result<Chain, TokenCustodyError> {
    let mut absolute = PathBuf::from("/");
    let root = fs::symlink_metadata(&absolute).map_err(|_| TokenCustodyError::PathUnavailable)?;
    let mut directories = vec![directory_identity(&root, process)?];
    let mut components = path.components().skip(1).peekable();
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(TokenCustodyError::UnsafePath);
        };
        absolute.push(name);
        let meta =
            fs::symlink_metadata(&absolute).map_err(|_| TokenCustodyError::PathUnavailable)?;
        if components.peek().is_none() {
            return Ok(Chain {
                directories,
                file: file_snapshot(&meta, process)?,
            });
        }
        directories.push(directory_identity(&meta, process)?);
    }
    Err(TokenCustodyError::UnsafePath)
}

fn open_component(parent: &File, name: &OsStr, flags: i32) -> Result<File, TokenCustodyError> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.contains(&b'/') || bytes == b"." || bytes == b".." {
        return Err(TokenCustodyError::UnsafePath);
    }
    let name = CString::new(bytes).map_err(|_| TokenCustodyError::UnsafePath)?;
    // SAFETY: retained parent directory descriptor, exact single validated
    // NUL-terminated component and non-creating read-only flags.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(TokenCustodyError::PathUnavailable);
    }
    // SAFETY: successful openat returns a fresh owned descriptor.
    Ok(File::from(unsafe { OwnedFd::from_raw_fd(fd) }))
}

fn protected_read(path: &Path, process: ProcessIdentity) -> Result<Vec<u8>, TokenCustodyError> {
    use TokenCustodyError::*;
    if process.uid == 0 {
        return Err(PrivilegedProcessUnproved);
    }
    if current_process() != process {
        return Err(ProcessIdentityChanged);
    }
    let before = inspect_path(path, process)?;
    if current_process() != process {
        return Err(ProcessIdentityChanged);
    }
    let root = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open("/")
        .map_err(|_| PathUnavailable)?;
    let meta = root.metadata().map_err(|_| DescriptorMismatch)?;
    if before.directories.first() != Some(&directory_identity(&meta, process)?) {
        return Err(DescriptorMismatch);
    }
    let mut directories = vec![root];
    let mut file = None;
    let mut components = path.components().skip(1).enumerate().peekable();
    while let Some((index, component)) = components.next() {
        let Component::Normal(name) = component else {
            return Err(UnsafePath);
        };
        let final_component = components.peek().is_none();
        let flags = libc::O_RDONLY
            | libc::O_NOFOLLOW
            | libc::O_CLOEXEC
            | if final_component {
                libc::O_NONBLOCK
            } else {
                libc::O_DIRECTORY
            };
        let descriptor =
            open_component(directories.last().ok_or(DescriptorMismatch)?, name, flags)?;
        let meta = descriptor.metadata().map_err(|_| DescriptorMismatch)?;
        if final_component {
            if file_snapshot(&meta, process)? != before.file {
                return Err(DescriptorMismatch);
            }
            file = Some(descriptor);
        } else {
            if before.directories.get(index + 1) != Some(&directory_identity(&meta, process)?) {
                return Err(DescriptorMismatch);
            }
            directories.push(descriptor);
        }
    }
    let mut file = file.ok_or(DescriptorMismatch)?;
    if current_process() != process {
        return Err(ProcessIdentityChanged);
    }
    let mut bytes = Vec::with_capacity(before.file.len as usize);
    (&mut file)
        .take(MAX_TOKEN_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ReadUnavailable)?;
    let after = file.metadata().map_err(|_| DescriptorMismatch)?;
    if bytes.len() as u64 != before.file.len
        || bytes.len() as u64 > MAX_TOKEN_BYTES
        || file_snapshot(&after, process)? != before.file
        || current_process() != process
    {
        return Err(DescriptorMismatch);
    }
    if directories.len() != before.directories.len() {
        return Err(DescriptorMismatch);
    }
    for (descriptor, expected) in directories.iter().zip(&before.directories) {
        let meta = descriptor.metadata().map_err(|_| DescriptorMismatch)?;
        if directory_identity(&meta, process)? != *expected {
            return Err(DescriptorMismatch);
        }
    }
    if inspect_path(path, process)? != before || current_process() != process {
        return Err(DescriptorMismatch);
    }
    Ok(bytes)
}

fn python_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{001c}'..='\u{001f}')
}
fn normalize_token(bytes: Vec<u8>) -> Result<String, TokenCustodyError> {
    let raw = String::from_utf8(bytes).map_err(|_| TokenCustodyError::InvalidToken)?;
    let token = raw.trim_matches(python_space);
    // Legacy strips and rejects empty/interior whitespace; refuse controls
    // conservatively rather than pass a malformed future HTTP header.
    if token.is_empty() || token.chars().any(|c| python_space(c) || c.is_control()) {
        return Err(TokenCustodyError::InvalidToken);
    }
    Ok(token.to_owned())
}

/// No Debug/Clone/serialization/value getter. The exact retained entry stays
/// borrowed; this is credential custody only, not a registry or route grant.
pub(super) struct OpaqueRegistryToken<'entry, 'account, 'store, 'owner, 'snapshot> {
    _entry: &'entry RetainedRegistryEntry<'account, 'store, 'owner, 'snapshot>,
    _value: String,
}

impl<'account, 'store, 'owner, 'snapshot>
    RetainedRegistryEntry<'account, 'store, 'owner, 'snapshot>
{
    /// Dormant actual protected source reader. The exact path is selected
    /// internally from the retained immutable startup snapshot, not an input.
    pub(super) fn acquire_protected_token<'entry>(
        &'entry self,
    ) -> Result<OpaqueRegistryToken<'entry, 'account, 'store, 'owner, 'snapshot>, TokenCustodyError>
    {
        use TokenCustodyError::*;
        self.recheck_same_entry(self.account, self.snapshot)
            .map_err(Entry)?;
        let identity = self
            .account
            .owner
            .current_identity(self.account.store)
            .map_err(|_| Entry(RegistryEntryError::ScopeMismatch))?;
        let reference = self
            .snapshot
            .protected_token_file_reference(identity.user_id(), &self.account.row.id, self.entry)
            .map_err(|error| match error {
                super::snapshot::SelectionError::MissingBinding => MissingBinding,
                super::snapshot::SelectionError::AmbiguousEntry => AmbiguousReference,
                _ => DescriptorMismatch,
            })?;
        let path = protected_path(reference)?;
        let process = current_process();
        let bytes = protected_read(path, process)?;
        self.recheck_same_entry(self.account, self.snapshot)
            .map_err(Entry)?;
        if current_process() != process {
            return Err(ProcessIdentityChanged);
        }
        Ok(OpaqueRegistryToken {
            _entry: self,
            _value: normalize_token(bytes)?,
        })
    }
}

#[cfg(feature = "telegram-native-registry-http")]
#[path = "configured_telegram_registry_http.rs"]
mod http_constructor;

#[cfg(test)]
#[path = "configured_telegram_registry_token_tests.rs"]
mod tests;

#[path = "configured_telegram_inbound_source.rs"]
mod inbound_source;
pub(crate) use inbound_source::{
    AuthenticatedPassiveTelegram, ConfiguredPassiveInboundRegistry, Error as PassiveInboundError,
};
