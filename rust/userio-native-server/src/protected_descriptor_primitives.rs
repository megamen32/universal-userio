//! Shared exact nonroot descriptor primitives; no file/credential access by itself.
use std::{
    ffi::CStr,
    fs::{File, Metadata},
    io,
    os::{fd::FromRawFd, unix::fs::MetadataExt},
};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CustodyError {
    UnsupportedOwner,
    InvalidMetadata,
    Changed,
    Unavailable,
    InvalidManifest,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Identity {
    pub(super) device: u64,
    pub(super) inode: u64,
    pub(super) mode: u32,
    pub(super) uid: u32,
    pub(super) gid: u32,
    pub(super) links: u64,
    pub(super) size: u64,
    pub(super) mtime: i64,
    pub(super) mtime_nsec: i64,
    pub(super) ctime: i64,
    pub(super) ctime_nsec: i64,
}

impl From<&Metadata> for Identity {
    fn from(m: &Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
            mode: m.mode(),
            uid: m.uid(),
            gid: m.gid(),
            links: m.nlink(),
            size: m.size(),
            mtime: m.mtime(),
            mtime_nsec: m.mtime_nsec(),
            ctime: m.ctime(),
            ctime_nsec: m.ctime_nsec(),
        }
    }
}

pub(super) fn effective_owner() -> (u32, u32) {
    // SAFETY: these libc functions have no pointer arguments or side effects.
    unsafe { (libc::geteuid(), libc::getegid()) }
}

pub(super) fn open_path_at(parent: i32, name: &CStr, directory: bool) -> io::Result<File> {
    let mut flags = libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    if directory {
        flags |= libc::O_DIRECTORY;
    }
    // SAFETY: name is NUL terminated, no O_CREAT mode needed, and fd is checked.
    let fd = unsafe { libc::openat(parent, name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat returned a new descriptor owned by this scope.
    Ok(unsafe { File::from_raw_fd(fd) })
}
