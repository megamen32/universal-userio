use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        loop {
            let path = std::env::temp_dir().join(format!(
                "userio-private-path-fixture-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => {
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
                    return Self(path);
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("fictional directory: {e}"),
            }
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn exact_unprivileged_projected_proc_status_and_no_capabilities() {
    let owner = EffectiveProcess { uid: 123, gid: 456 };
    let status="Uid:\t123 123 123 123\nGid:\t456 456 456 456\nCapInh:\t0000\nCapPrm:\t0000\nCapEff:\t0000\nCapAmb:\t0000\n";
    assert!(verify_status(status, owner));
    assert!(!verify_status(
        &status.replace("123 123 123 123", "123 123 123 0"),
        owner
    ));
    assert!(!verify_status(
        &status.replace("CapEff:\t0000", "CapEff:\t0001"),
        owner
    ));
    assert!(!verify_status(
        &status.replace("CapAmb:\t0000\n", ""),
        owner
    ));
}

#[test]
fn fictional_sidecar_regular_or_symlink_refused_no_open() {
    let fixture = Fixture::new();
    let path = fixture.0.join("fictional-db");
    assert_eq!(ensure_no_sidecars(&path), Ok(()));
    let wal = fixture.0.join("fictional-db-wal");
    fs::write(&wal, b"fictional sidecar").unwrap();
    assert_eq!(
        ensure_no_sidecars(&path),
        Err(PrivatePathWriterError::SidecarPresent)
    );
    fs::remove_file(wal).unwrap();
    let shm = fixture.0.join("fictional-db-shm");
    symlink(fixture.0.join("missing-fictional"), &shm).unwrap();
    assert_eq!(
        ensure_no_sidecars(&path),
        Err(PrivatePathWriterError::SidecarPresent)
    );
}

#[test]
fn fictional_private_path_metadata_never_falls_back_to_untrusted_shape() {
    let fixture = Fixture::new();
    let path = fixture.0.join("fictional.sqlite");
    fs::write(&path, b"fictional metadata fixture, not a valid database").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let owner = effective_process();
    if owner.uid == 0 {
        assert!(super::super::select_writer(Some(path.into_os_string()), None, owner).is_err());
        return;
    }
    let selected =
        super::super::select_writer(Some(path.clone().into_os_string()), None, owner).unwrap();
    // Modern local mount support depends on this disposable harness. Either
    // exact facts or an explicit refusal, never another opening method.
    match inspect_private_path(&selected) {
        Ok(facts) => {
            assert_eq!(facts.file_links, 1);
            assert!(facts.chain.iter().all(|fact| fact.mount_id != 0));
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(matches!(
                inspect_private_path(&selected),
                Err(PrivatePathWriterError::UnsafePath)
            ));
        }
        Err(
            PrivatePathWriterError::MountUnavailable
            | PrivatePathWriterError::UntrustedFilesystem
            | PrivatePathWriterError::UnsafePath,
        ) => {}
        Err(error) => panic!("unexpected fictional metadata error: {error:?}"),
    }
}

// Positive native RW constructor acceptance requires a standalone
// single-thread process with a dedicated supported private temp filesystem;
// normal libtest is multi-threaded. Never bypass that production guard here.
