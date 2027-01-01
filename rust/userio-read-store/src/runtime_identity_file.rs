//! Startup adapter for the single explicitly configured public release file.
//! Not a request path, discovery operation, credential reader, or Git fallback.
//! Caller must provide a deployment-owned path under trusted ancestors. This
//! adapter never follows the final component; it does not establish authority
//! over the deployment directory or validate its provenance.

use crate::runtime_identity::RuntimeIdentity;
use std::path::Path;

pub(crate) fn load_release_identity(path: &Path) -> RuntimeIdentity {
    #[cfg(unix)]
    {
        unix::load(path).unwrap_or_default()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        RuntimeIdentity::default()
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use crate::runtime_identity::ReleaseFileFacts;
    use std::{
        fs::{self, Metadata, OpenOptions},
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };

    const MAX_BYTES: u64 = 4096;

    fn acceptable(meta: &Metadata) -> bool {
        meta.is_file() && meta.mode() & 0o7777 == 0o644 && meta.len() <= MAX_BYTES
    }

    fn same_snapshot(a: &Metadata, b: &Metadata) -> bool {
        acceptable(a)
            && acceptable(b)
            && a.dev() == b.dev()
            && a.ino() == b.ino()
            && a.len() == b.len()
            && a.mtime() == b.mtime()
            && a.mtime_nsec() == b.mtime_nsec()
            && a.ctime() == b.ctime()
            && a.ctime_nsec() == b.ctime_nsec()
    }

    pub(super) fn load(path: &Path) -> Option<RuntimeIdentity> {
        // Refuse known non-regular objects before open. NOFOLLOW and NONBLOCK
        // also handle final-component replacement between lstat and open:
        // no symlink traversal or FIFO wait. Never read a changed descriptor.
        let initial = fs::symlink_metadata(path).ok()?;
        if !acceptable(&initial) {
            return None;
        }
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .ok()?;
        let opened = file.metadata().ok()?;
        if !same_snapshot(&initial, &opened) {
            return None;
        }
        let mut bytes = Vec::with_capacity(opened.len() as usize);
        (&mut file)
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        let after = file.metadata().ok()?;
        let current = fs::symlink_metadata(path).ok()?;
        if !same_snapshot(&opened, &after) || !same_snapshot(&after, &current) {
            return None;
        }
        Some(RuntimeIdentity::from_release_facts(Some(
            ReleaseFileFacts {
                regular_file: after.is_file(),
                mode: after.mode() & 0o7777,
                reported_size: after.len(),
                bytes: &bytes,
            },
        )))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        fs::{self, Permissions},
        os::unix::fs::{symlink, PermissionsExt},
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let path = std::env::temp_dir().join(format!(
                    "userio-public-release-fixture-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("fixture directory: {e}"),
                }
            }
        }
        fn write(&self, bytes: &[u8], mode: u32) -> PathBuf {
            let path = self.0.join("release.json");
            fs::write(&path, bytes).unwrap();
            fs::set_permissions(&path, Permissions::from_mode(mode)).unwrap();
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn payload() -> serde_json::Value {
        json!({"schema_version":1,"commit":"a".repeat(40),"manifest_sha256":"b".repeat(64)})
    }

    #[test]
    fn exact_public_file_and_inclusive_size_boundary() {
        let f = Fixture::new();
        let mut bytes = payload().to_string().into_bytes();
        bytes.resize(4096, b' ');
        let p = f.write(&bytes, 0o644);
        let mut expected = payload();
        expected["verified"] = json!(true);
        assert_eq!(load_release_identity(&p).public_fields(), expected);
        bytes.push(b' ');
        assert_eq!(
            load_release_identity(&f.write(&bytes, 0o644)),
            RuntimeIdentity::default()
        );
    }

    #[test]
    fn missing_wrong_mode_nonregular_symlink_and_invalid_content_unverified() {
        let f = Fixture::new();
        assert_eq!(
            load_release_identity(&f.0.join("missing")),
            RuntimeIdentity::default()
        );
        assert_eq!(load_release_identity(&f.0), RuntimeIdentity::default());
        let bytes = payload().to_string().into_bytes();
        for mode in [0o600, 0o666, 0o1644] {
            assert_eq!(
                load_release_identity(&f.write(&bytes, mode)),
                RuntimeIdentity::default()
            );
        }
        let target = f.write(&bytes, 0o644);
        let link = f.0.join("link");
        symlink(&target, &link).unwrap();
        assert_eq!(load_release_identity(&link), RuntimeIdentity::default());
        fs::remove_file(target).unwrap();
        assert_eq!(load_release_identity(&link), RuntimeIdentity::default());
        for malformed in [b"not-json".as_slice(), b"\xff", b"{}"] {
            assert_eq!(
                load_release_identity(&f.write(malformed, 0o644)),
                RuntimeIdentity::default()
            );
        }
        let mut extra = payload();
        extra["extra"] = json!("synthetic");
        assert_eq!(
            load_release_identity(&f.write(extra.to_string().as_bytes(), 0o644)),
            RuntimeIdentity::default()
        );
    }
}

#[cfg(all(test, not(unix)))]
#[test]
fn unsupported_platform_is_unverified() {
    assert_eq!(
        load_release_identity(Path::new("not-read")),
        RuntimeIdentity::default()
    );
}
