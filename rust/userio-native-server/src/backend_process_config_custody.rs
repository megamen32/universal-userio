//! Fixed backend manifest metadata only. Never reads manifest contents or launches a worker.
//! O_PATH deliberately does not constitute a readable descriptor or application authority.
use std::{
    ffi::CStr,
    fs::{self, File, Metadata},
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::{Path, PathBuf},
};

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const COMPONENTS: [&CStr; 3] = [c"etc", c"userio-containers", c"processes.json"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CustodyError {
    UnsupportedOwner,
    InvalidMetadata,
    Changed,
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    links: u64,
    size: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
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

fn effective_owner() -> (u32, u32) {
    // SAFETY: these libc functions have no pointer arguments or side effects.
    unsafe { (libc::geteuid(), libc::getegid()) }
}

fn validate(m: &Metadata, index: usize, owner: (u32, u32)) -> Result<(), CustodyError> {
    let (uid, gid) = owner;
    if uid == 0 {
        return Err(CustodyError::UnsupportedOwner);
    }
    let mode = m.mode() & 0o7777;
    let valid = match index {
        0 | 1 => m.is_dir() && (m.uid() == 0 || m.uid() == uid) && mode & 0o022 == 0,
        2 => m.is_dir() && m.uid() == uid && m.gid() == gid && mode == 0o700,
        3 => {
            m.is_file()
                && m.uid() == uid
                && m.gid() == gid
                && mode == 0o600
                && m.nlink() == 1
                && (1..=MAX_MANIFEST_BYTES).contains(&m.size())
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(CustodyError::InvalidMetadata)
    }
}

fn open_path_at(parent: i32, name: &CStr, directory: bool) -> io::Result<File> {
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

struct BackendManifestMetadata {
    owner: (u32, u32),
    paths: Vec<PathBuf>,
    descriptors: Vec<File>,
    identities: Vec<Identity>,
}

impl BackendManifestMetadata {
    /// A metadata recheck, not an atomic open-for-read or a credential.
    fn recheck(&self) -> Result<(), CustodyError> {
        if effective_owner() != self.owner {
            return Err(CustodyError::Changed);
        }
        for (index, ((path, descriptor), identity)) in self
            .paths
            .iter()
            .zip(&self.descriptors)
            .zip(&self.identities)
            .enumerate()
        {
            let path_meta = fs::symlink_metadata(path).map_err(|_| CustodyError::Unavailable)?;
            let fd_meta = descriptor
                .metadata()
                .map_err(|_| CustodyError::Unavailable)?;
            validate(&path_meta, index, self.owner)?;
            validate(&fd_meta, index, self.owner)?;
            if Identity::from(&path_meta) != *identity || Identity::from(&fd_meta) != *identity {
                return Err(CustodyError::Changed);
            }
        }
        Ok(())
    }
}

/// No selection argument, arbitrary paths or descriptor export. Feature-off startup never calls it.
fn select_current_process_backend_config_metadata() -> Result<BackendManifestMetadata, CustodyError>
{
    let root = open_path_at(libc::AT_FDCWD, c"/", true).map_err(|_| CustodyError::Unavailable)?;
    observe_fixed_components(root, Path::new("/"))
}

fn observe_fixed_components(
    root: File,
    path: &Path,
) -> Result<BackendManifestMetadata, CustodyError> {
    let owner = effective_owner();
    let mut custody = BackendManifestMetadata {
        owner,
        paths: vec![path.to_owned()],
        descriptors: vec![root],
        identities: Vec::new(),
    };
    for (index, component) in COMPONENTS.iter().enumerate() {
        let next = open_path_at(
            custody.descriptors.last().unwrap().as_raw_fd(),
            component,
            index != 2,
        )
        .map_err(|_| CustodyError::Unavailable)?;
        custody.paths.push(
            custody
                .paths
                .last()
                .unwrap()
                .join(component.to_str().unwrap()),
        );
        custody.descriptors.push(next);
    }
    for (index, descriptor) in custody.descriptors.iter().enumerate() {
        let meta = descriptor
            .metadata()
            .map_err(|_| CustodyError::Unavailable)?;
        validate(&meta, index, owner)?;
        custody.identities.push(Identity::from(&meta));
    }
    custody.recheck()?;
    Ok(custody)
}

#[cfg(test)]
#[path = "backend_process_config_custody_tests.rs"]
mod tests;
