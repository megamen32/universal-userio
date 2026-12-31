//! Metadata-only custody for the configured process CA path. Never opens
//! the file, reads certificate contents, parses roots, creates TLS context,
//! or authorizes provider send. A future opener must bind the same open-file
//! identity and bounded verified contents before using this source.
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super) enum CaMetadataError {
    InvalidPath,
    Unavailable,
    Unprotected,
    Changed,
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
            file = Some(CaFileIdentity {
                links: meta.nlink(),
                size: meta.size(),
                mtime: meta.mtime(),
                mtime_nsec: meta.mtime_nsec(),
                ctime: meta.ctime(),
                ctime_nsec: meta.ctime_nsec(),
            });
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
}
