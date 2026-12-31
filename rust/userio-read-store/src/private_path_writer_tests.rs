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

// Each filesystem-backed descriptor test runs alone in a child test process.
// The production descriptor scan deliberately refuses disappearing unrelated
// proc entries, so ordinary parallel libtest threads are not an acceptance host.
fn retained_fd_test_isolated(name: &str) -> bool {
    const CHILD: &str = "USERIO_PRIVATE_FD_SYNTHETIC_TEST_CHILD";
    if std::env::var(CHILD).ok().as_deref() == Some(name) {
        return true;
    }
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg(name)
        .arg("--test-threads=1")
        .arg("--nocapture")
        .env(CHILD, name)
        .status()
        .unwrap();
    assert!(status.success());
    false
}

fn retained_fd_fixture_facts(path: &Path) -> Option<PrivatePathFacts> {
    let metadata = fs::metadata(path).unwrap();
    let stat = match statx_metadata(path) {
        Ok(value) => value,
        Err(PrivatePathWriterError::MountUnavailable) => {
            eprintln!("synthetic unique statx mount unsupported; no production readiness claimed");
            return None;
        }
        Err(error) => panic!("unexpected synthetic statx issue: {error:?}"),
    };
    Some(PrivatePathFacts {
        chain: vec![MountPathIdentity {
            path: PathIdentity {
                device: metadata.dev(),
                inode: metadata.ino(),
                mode: metadata.mode(),
                uid: metadata.uid(),
                gid: metadata.gid(),
            },
            mount_id: stat.stx_mnt_id,
            filesystem: filesystem_type(path).unwrap(),
        }],
        file_size: metadata.len(),
        file_links: metadata.nlink() as u32,
    })
}

#[test]
fn retained_database_descriptor_native_fixture_mount_refusal() {
    if !retained_fd_test_isolated("retained_database_descriptor_native_fixture_mount_refusal") {
        return;
    }
    let fixture = Fixture::new();
    let path = fixture.0.join("fictional.sqlite");
    let db = Connection::open_with_flags_and_vfs(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        "unix",
    )
    .unwrap();
    db.execute_batch("CREATE TABLE fictional(value INTEGER); INSERT INTO fictional VALUES(1);")
        .unwrap();
    let Some(mut facts) = retained_fd_fixture_facts(&path) else {
        return;
    };
    let original =
        observe_main_database_descriptor(&facts).expect("one live writable SQLite descriptor");
    assert_eq!(observe_main_database_descriptor(&facts).unwrap(), original);
    // One inode match is insufficient: the actual unique mount must be the
    // selected one. This changes only fictional expected metadata.
    facts.chain[0].mount_id ^= 1;
    assert!(
        observe_main_database_descriptor(&facts).is_err(),
        "one descriptor on a different selected mount must not be accepted"
    );
}

#[test]
fn retained_database_descriptor_native_fixture_access_refusal() {
    if !retained_fd_test_isolated("retained_database_descriptor_native_fixture_access_refusal") {
        return;
    }
    let fixture = Fixture::new();
    let path = fixture.0.join("fictional.sqlite");
    let db = Connection::open_with_flags_and_vfs(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        "unix",
    )
    .unwrap();
    db.execute_batch("CREATE TABLE fictional(value INTEGER);")
        .unwrap();
    let Some(facts) = retained_fd_fixture_facts(&path) else {
        return;
    };
    assert!(observe_main_database_descriptor(&facts).is_ok());
    drop(db);
    let read_only = fs::File::open(&path).unwrap();
    assert!(
        observe_main_database_descriptor(&facts).is_err(),
        "one matching read-only descriptor must not attest writable custody"
    );
    drop(read_only);
}

#[test]
fn retained_database_descriptor_native_fixture_reopened_number() {
    if !retained_fd_test_isolated("retained_database_descriptor_native_fixture_reopened_number") {
        return;
    }
    let fixture = Fixture::new();
    let path = fixture.0.join("fictional.sqlite");
    let db = Connection::open_with_flags_and_vfs(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        "unix",
    )
    .unwrap();
    db.execute_batch("CREATE TABLE fictional(value INTEGER);")
        .unwrap();
    let Some(facts) = retained_fd_fixture_facts(&path) else {
        return;
    };
    let old = observe_main_database_descriptor(&facts).unwrap();
    drop(db);
    // Occupy the vacated slot using an unrelated disposable file. A fresh
    // SQLite open on the same inode should not masquerade as the old
    // matching descriptor number merely because the count is still one.
    let other = fixture.0.join("fictional-other");
    fs::write(&other, b"fictional").unwrap();
    let _filler = fs::File::open(&other).unwrap();
    let reopened =
        Connection::open_with_flags_and_vfs(&path, OpenFlags::SQLITE_OPEN_READ_WRITE, "unix")
            .unwrap();
    let new = observe_main_database_descriptor(&facts).unwrap();
    assert_ne!(
        old, new,
        "reopened file at another descriptor number is not unchanged observation"
    );
    drop(reopened);
}

#[test]
fn readonly_container_ancestor_never_admits_overlay_database_or_writable_ancestor() {
    let overlay = libc::OVERLAYFS_SUPER_MAGIC as i64;
    let ext4 = libc::EXT4_SUPER_MAGIC as i64;
    assert!(writer_path_filesystem(ext4, false, false, 65532, 0o600));
    assert!(writer_path_filesystem(overlay, true, true, 0, 0o755));
    assert!(!writer_path_filesystem(overlay, false, true, 0, 0o755));
    assert!(!writer_path_filesystem(overlay, true, false, 0, 0o755));
    assert!(!writer_path_filesystem(overlay, true, true, 65532, 0o755));
    assert!(!writer_path_filesystem(overlay, true, true, 0, 0o777));
}
