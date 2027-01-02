use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "userio-config-metadata-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&p).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(p.join("etc")).unwrap();
        fs::set_permissions(p.join("etc"), fs::Permissions::from_mode(0o700)).unwrap();
        let private = p.join("etc/userio-containers");
        fs::create_dir(&private).unwrap();
        fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(private.join("processes.json"), b"fictional").unwrap();
        fs::set_permissions(
            private.join("processes.json"),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        Self(p)
    }
    fn observe(&self) -> Result<BackendManifestMetadata, CustodyError> {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(self.0.as_os_str().as_bytes()).unwrap();
        let root = open_path_at(libc::AT_FDCWD, &name, true).unwrap();
        observe_fixed_components(root, &self.0)
    }
    fn file(&self) -> PathBuf {
        self.0.join("etc/userio-containers/processes.json")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn metadata_custody_refuses_root_or_retains_exact_unprivileged_fixture() {
    let f = Fixture::new();
    if effective_owner().0 == 0 {
        assert!(matches!(f.observe(), Err(CustodyError::UnsupportedOwner)));
        return;
    }
    let held = f.observe().unwrap();
    assert_eq!(held.recheck(), Ok(()));
    fs::rename(f.file(), f.file().with_extension("old")).unwrap();
    fs::write(f.file(), b"fictional").unwrap();
    fs::set_permissions(f.file(), fs::Permissions::from_mode(0o600)).unwrap();
    assert!(held.recheck().is_err());
}
#[test]
fn refuses_permissions_hardlinks_and_symlinks() {
    let f = Fixture::new();
    if effective_owner().0 == 0 {
        return;
    }
    for directory in [&f.0, &f.0.join("etc")] {
        fs::set_permissions(directory, fs::Permissions::from_mode(0o770)).unwrap();
        assert!(matches!(f.observe(), Err(CustodyError::InvalidMetadata)));
        fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
    }
    assert!(f.observe().is_ok());
    fs::set_permissions(f.file(), fs::Permissions::from_mode(0o640)).unwrap();
    assert!(f.observe().is_err());
    fs::set_permissions(f.file(), fs::Permissions::from_mode(0o600)).unwrap();
    let other = f.file().with_extension("other");
    fs::hard_link(f.file(), &other).unwrap();
    assert!(f.observe().is_err());
    fs::remove_file(f.file()).unwrap();
    symlink(other, f.file()).unwrap();
    assert!(f.observe().is_err());
}

#[test]
fn bounded_exact_read_decodes_only_unchanged_fictional_manifest() {
    let f = Fixture::new();
    if effective_owner().0 == 0 {
        return;
    }
    fs::write(f.file(), br#"{"processes":[{"name":"core","command":["python","-m","universal_userio.runtime"],"environment":{"FIXTURE":"fictional"}}]}"#).unwrap();
    let retained = f.observe().unwrap().read_known_manifest().unwrap();
    assert_eq!(retained.metadata.recheck(), Ok(()));
    let before = f.observe().unwrap();
    fs::write(f.file(), b"changed").unwrap();
    assert!(before.read_known_manifest().is_err());
    let malformed = f.observe().unwrap();
    assert!(matches!(
        malformed.read_known_manifest(),
        Err(CustodyError::InvalidManifest)
    ));
}

#[test]
fn actual_owned_supervisor_is_unstarted_in_exact_protected_manifest_order() {
    let f = Fixture::new();
    if effective_owner().0 == 0 {
        return;
    }
    let ((uid, gid), groups) = current_process_identity().unwrap();
    let rows = [
        serde_json::json!({"name":"telegram","command":["/usr/local/bin/userio-telegram-grammers"],"cwd":"/opt/universal-userio","uid":uid,"gid":gid,"groups":groups,"environment":{}}),
        serde_json::json!({"name":"core","command":["python","-m","universal_userio.runtime"],"cwd":"/opt/universal-userio","uid":uid,"gid":gid,"groups":groups,"environment":{}}),
        serde_json::json!({"name":"sms","command":["python","-m","universal_userio.sms_ingress"],"cwd":"/opt/universal-userio","uid":uid,"gid":gid,"groups":groups,"environment":{}}),
    ];
    fs::write(
        f.file(),
        serde_json::to_vec(&serde_json::json!({"processes":rows})).unwrap(),
    )
    .unwrap();
    let protected = f
        .observe()
        .unwrap()
        .read_known_manifest()
        .unwrap()
        .into_matching_backend_role_specs()
        .unwrap()
        .into_unstarted_supervisor()
        .unwrap();
    let report = protected.supervisor.report();
    assert_eq!(
        report
            .workers
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        ["telegram", "core", "sms"]
    );
    assert!(report.workers.iter().all(|row| row.generation.is_none()
        && !row.initial_start_pending
        && !row.replacement_pending
        && row.status == crate::worker_lifecycle::WorkerStatus::NotStarted));
    assert_eq!(protected.protected.metadata.recheck(), Ok(()));
}
