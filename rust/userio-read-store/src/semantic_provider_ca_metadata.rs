//! Protected configured CA pathname and bounded same-open byte custody.
//! No public path/byte getter, certificate export, TLS handshake or provider
//! send. The configured CA context is built only from verified descriptor bytes.
use std::{
    ffi::CString,
    fs::{self, File},
    io::Read,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path, PathBuf},
};
use userio_provider_http::semantic_tls_contract::{
    configured_ca_tls_context, ConfiguredCaTlsContext, SemanticTlsConfigError,
    MAX_CONFIGURED_CA_BYTES,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super) enum CaMetadataError {
    InvalidPath,
    Unavailable,
    Unprotected,
    Changed,
    TooLarge,
}

#[derive(Eq, PartialEq)]
struct PathComponentIdentity {
    device: u64,
    inode: u64,
    mode: u32,
    uid: u32,
    gid: u32,
}

impl From<&fs::Metadata> for PathComponentIdentity {
    fn from(meta: &fs::Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            mode: meta.mode(),
            uid: meta.uid(),
            gid: meta.gid(),
        }
    }
}

#[derive(Eq, PartialEq)]
struct CaFileIdentity {
    links: u64,
    size: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
}

impl From<&fs::Metadata> for CaFileIdentity {
    fn from(meta: &fs::Metadata) -> Self {
        Self {
            links: meta.nlink(),
            size: meta.size(),
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
        }
    }
}

/// Exact, protected pathname metadata, not a file descriptor or TLS proof.
/// No path getter, raw contents, Debug or external constructor.
#[derive(Eq, PartialEq)]
pub(super) struct ProtectedCaMetadataWitness {
    path: PathBuf,
    owner: u32,
    ancestors_and_file: Vec<PathComponentIdentity>,
    file: CaFileIdentity,
}

fn path_exact(path: &Path) -> Result<PathBuf, CaMetadataError> {
    use CaMetadataError::InvalidPath;
    // The retained semantic runtime has no trusted relative CA cwd witness.
    // Refuse ambiguous/path-normalizing forms rather than inventing one.
    if !path.is_absolute() {
        return Err(InvalidPath);
    }
    let mut exact = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::Normal(_) => exact.push(component.as_os_str()),
            _ => return Err(InvalidPath),
        }
    }
    if exact.parent().is_none() || exact.as_os_str() != path.as_os_str() {
        return Err(InvalidPath);
    }
    Ok(exact)
}

fn inspect_protected(
    path: &Path,
    owner: u32,
) -> Result<ProtectedCaMetadataWitness, CaMetadataError> {
    use CaMetadataError::*;
    let path = path_exact(path)?;
    let mut prefix = PathBuf::new();
    let mut chain = Vec::new();
    let components: Vec<_> = path.components().collect();
    let mut file = None;
    for (index, component) in components.iter().enumerate() {
        prefix.push(component.as_os_str());
        // No canonicalize/symlink following, file open or content read.
        let meta = fs::symlink_metadata(&prefix).map_err(|_| Unavailable)?;
        let final_component = index + 1 == components.len();
        if meta.uid() != 0 && meta.uid() != owner {
            return Err(Unprotected);
        }
        if final_component {
            if !meta.is_file() || meta.mode() & 0o7022 != 0 || meta.nlink() != 1 || meta.size() == 0
            {
                return Err(Unprotected);
            }
            file = Some(CaFileIdentity::from(&meta));
        } else {
            // A root-owned sticky shared directory (e.g. /tmp) protects
            // trusted-owned children from other users renaming them. Every
            // following component must still be root/euid-owned and safe.
            let shared_root_sticky = meta.uid() == 0 && meta.mode() & 0o1000 != 0;
            if !meta.is_dir() || (meta.mode() & 0o022 != 0 && !shared_root_sticky) {
                return Err(Unprotected);
            }
        }
        chain.push(PathComponentIdentity::from(&meta));
    }
    Ok(ProtectedCaMetadataWitness {
        path,
        owner,
        ancestors_and_file: chain,
        file: file.ok_or(Unavailable)?,
    })
}

impl ProtectedCaMetadataWitness {
    /// Actual selected process path only in the enclosing private source.
    /// No configured missing/unsafe path is treated as default trust.
    pub(super) fn observe_selected(path: &Path) -> Result<Self, CaMetadataError> {
        // SAFETY: process effective UID query takes no pointers.
        let owner = unsafe { libc::geteuid() };
        inspect_protected(path, owner)
    }

    pub(super) fn recheck_selected(&self, path: &Path) -> Result<(), CaMetadataError> {
        let fresh = Self::observe_selected(path)?;
        if fresh != *self {
            return Err(CaMetadataError::Changed);
        }
        Ok(())
    }
}

/// Only this exact protected source can create byte custody. No raw bytes
/// getter, serialization, Debug, file descriptor export or general access.
pub(super) struct ProtectedCaBytes {
    bytes: Vec<u8>,
}
impl ProtectedCaBytes {
    pub(super) fn configured_context(
        &self,
    ) -> Result<ConfiguredCaTlsContext, SemanticTlsConfigError> {
        configured_ca_tls_context(&self.bytes)
    }
    pub(super) fn same_bytes(&self, other: &Self) -> bool {
        self.bytes == other.bytes
    }
}

fn open_root_descriptor() -> Result<File, CaMetadataError> {
    // SAFETY: fixed NUL-terminated root, read-only directory, no create.
    let fd = unsafe {
        libc::open(
            c"/".as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(CaMetadataError::Unavailable);
    }
    // SAFETY: successful open returned an owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn open_child_descriptor(
    parent: &File,
    component: &std::ffi::OsStr,
    directory: bool,
) -> Result<File, CaMetadataError> {
    let name = CString::new(component.as_bytes()).map_err(|_| CaMetadataError::InvalidPath)?;
    // Directories are traversed by already opened descriptor. The final
    // NONBLOCK flag prevents hanging if a FIFO replaces a witnessed file.
    let mut flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
    if directory {
        flags |= libc::O_DIRECTORY
    }
    // SAFETY: parent descriptor live, name NUL-terminated, no create mode.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(CaMetadataError::Unavailable);
    }
    // SAFETY: successful openat returned an owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

impl ProtectedCaMetadataWitness {
    fn open_protected_chain(&self) -> Result<Vec<File>, CaMetadataError> {
        let mut descriptors = vec![open_root_descriptor()?];
        let components: Vec<_> = self.path.components().collect();
        if components.len() != self.ancestors_and_file.len()
            || !matches!(components.first(), Some(Component::RootDir))
        {
            return Err(CaMetadataError::Changed);
        }
        let root = descriptors
            .first()
            .ok_or(CaMetadataError::Unavailable)?
            .metadata()
            .map_err(|_| CaMetadataError::Unavailable)?;
        if !root.is_dir() || PathComponentIdentity::from(&root) != self.ancestors_and_file[0] {
            return Err(CaMetadataError::Changed);
        }
        for (index, component) in components.iter().enumerate().skip(1) {
            let Component::Normal(name) = component else {
                return Err(CaMetadataError::InvalidPath);
            };
            let parent = descriptors.last().ok_or(CaMetadataError::Unavailable)?;
            let child = open_child_descriptor(parent, name, index + 1 < components.len())?;
            descriptors.push(child);
            // Refuse drift before using a newly opened directory to descend.
            let meta = descriptors
                .last()
                .ok_or(CaMetadataError::Unavailable)?
                .metadata()
                .map_err(|_| CaMetadataError::Unavailable)?;
            if PathComponentIdentity::from(&meta) != self.ancestors_and_file[index] {
                return Err(CaMetadataError::Changed);
            }
        }
        self.verify_open_chain(&descriptors)?;
        Ok(descriptors)
    }

    fn verify_open_chain(&self, descriptors: &[File]) -> Result<(), CaMetadataError> {
        // SAFETY: effective UID query takes no pointers.
        if unsafe { libc::geteuid() } != self.owner
            || descriptors.len() != self.ancestors_and_file.len()
        {
            return Err(CaMetadataError::Changed);
        }
        for (index, (descriptor, identity)) in
            descriptors.iter().zip(&self.ancestors_and_file).enumerate()
        {
            let meta = descriptor
                .metadata()
                .map_err(|_| CaMetadataError::Unavailable)?;
            let final_component = index + 1 == descriptors.len();
            if PathComponentIdentity::from(&meta) != *identity
                || (final_component
                    && (!meta.is_file() || CaFileIdentity::from(&meta) != self.file))
                || (!final_component && !meta.is_dir())
            {
                return Err(CaMetadataError::Changed);
            }
        }
        Ok(())
    }

    /// Exact path/owner/ancestry metadata before open, exact same descriptors
    /// before and after a bounded read, then exact pathname recheck. No
    /// fallback on configured missing/unsafe/mutated/oversize CA.
    pub(super) fn read_same_open(&self, path: &Path) -> Result<ProtectedCaBytes, CaMetadataError> {
        use CaMetadataError::*;
        self.recheck_selected(path)?;
        if self.file.size > MAX_CONFIGURED_CA_BYTES as u64 {
            return Err(TooLarge);
        }
        let mut descriptors = self.open_protected_chain()?;
        let mut bytes = Vec::new();
        descriptors
            .last_mut()
            .ok_or(Unavailable)?
            .take((MAX_CONFIGURED_CA_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| Unavailable)?;
        self.verify_open_chain(&descriptors)?;
        self.recheck_selected(path)?;
        if bytes.len() > MAX_CONFIGURED_CA_BYTES {
            return Err(TooLarge);
        }
        if bytes.is_empty() || bytes.len() as u64 != self.file.size {
            return Err(Changed);
        }
        Ok(ProtectedCaBytes { bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::{symlink, PermissionsExt},
        sync::atomic::{AtomicU64, Ordering},
    };
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let root = std::env::temp_dir().canonicalize().unwrap();
            let path = root.join(format!(
                "fictional-ca-metadata-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            Self(path)
        }
        fn file(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, b"fictional metadata fixture, not a certificate").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn exact_path_rechecks_metadata_and_detects_replacement() {
        let fixture = Fixture::new();
        let path = fixture.file("ca-fixture");
        let witness = ProtectedCaMetadataWitness::observe_selected(&path).unwrap();
        witness.recheck_selected(&path).unwrap();
        let replacement = fixture.file("replacement");
        fs::rename(replacement, &path).unwrap();
        assert_eq!(
            witness.recheck_selected(&path),
            Err(CaMetadataError::Changed)
        );
    }
    #[test]
    fn configured_missing_relative_symlink_and_unprotected_refuse() {
        let fixture = Fixture::new();
        let path = fixture.file("ca-fixture");
        let alias = fixture.0.join("alias");
        symlink(&path, &alias).unwrap();
        assert_eq!(
            ProtectedCaMetadataWitness::observe_selected(&alias).err(),
            Some(CaMetadataError::Unprotected)
        );
        let hard = fixture.0.join("hard");
        fs::hard_link(&path, &hard).unwrap();
        assert_eq!(
            ProtectedCaMetadataWitness::observe_selected(&path).err(),
            Some(CaMetadataError::Unprotected)
        );
        fs::remove_file(hard).unwrap();
        assert_eq!(
            ProtectedCaMetadataWitness::observe_selected(Path::new("relative-ca")).err(),
            Some(CaMetadataError::InvalidPath)
        );
        assert_eq!(
            ProtectedCaMetadataWitness::observe_selected(&fixture.0.join("missing")).err(),
            Some(CaMetadataError::Unavailable)
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
        assert_eq!(
            ProtectedCaMetadataWitness::observe_selected(&path).err(),
            Some(CaMetadataError::Unprotected)
        );
    }

    #[test]
    fn same_open_valid_fictional_pem_and_exact_bytes_recheck() {
        let fixture = Fixture::new();
        let path = fixture.file("fictional-pem");
        fs::write(
            &path,
            include_bytes!("../../userio-provider-http/tests/fixtures/semantic_fictional_ca.pem"),
        )
        .unwrap();
        let witness = ProtectedCaMetadataWitness::observe_selected(&path).unwrap();
        let bytes = witness.read_same_open(&path).unwrap();
        assert!(bytes.configured_context().is_ok());
        let again = witness.read_same_open(&path).unwrap();
        assert!(bytes.same_bytes(&again));
        let chain = witness.open_protected_chain().unwrap();
        let replacement = fixture.file("replacement-pem");
        fs::rename(replacement, &path).unwrap();
        // Open descriptors still name the original inode, whose link/ctime
        // metadata changed on replacement; descriptor and path both refuse.
        assert_eq!(
            witness.verify_open_chain(&chain),
            Err(CaMetadataError::Changed)
        );
        assert_eq!(
            witness.read_same_open(&path).err(),
            Some(CaMetadataError::Changed)
        );
    }

    #[test]
    fn same_open_malformed_and_oversize_never_default_trust() {
        let fixture = Fixture::new();
        let malformed = fixture.file("malformed-ca");
        let witness = ProtectedCaMetadataWitness::observe_selected(&malformed).unwrap();
        let bytes = witness.read_same_open(&malformed).unwrap();
        assert_eq!(
            bytes.configured_context().err(),
            Some(SemanticTlsConfigError::InvalidPem)
        );
        let oversized = fixture.file("oversized-ca");
        File::options()
            .write(true)
            .open(&oversized)
            .unwrap()
            .set_len((MAX_CONFIGURED_CA_BYTES + 1) as u64)
            .unwrap();
        let witness = ProtectedCaMetadataWitness::observe_selected(&oversized).unwrap();
        assert_eq!(
            witness.read_same_open(&oversized).err(),
            Some(CaMetadataError::TooLarge)
        );
    }
}
