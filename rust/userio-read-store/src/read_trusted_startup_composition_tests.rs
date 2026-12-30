use super::super::{select_startup, DATABASE, RELEASE};
use super::*;
use crate::core_read_dependency_plan::ReadCoreRequirement;
use rusqlite::Connection;
use serde_json::json;
use std::{
    ffi::OsString,
    os::unix::fs::{symlink, PermissionsExt},
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // Only this test-owned directory. Canonicalizing the test temp root
        // avoids OS-defined /var symlinks before creating the fixture.
        let root = std::env::temp_dir().canonicalize().unwrap();
        loop {
            let path = root.join(format!(
                "userio-trusted-startup-fixture-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => {
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
                    return Self(path);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("fixture directory: {e}"),
            }
        }
    }

    fn database(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE fixture(value TEXT); INSERT INTO fixture VALUES('fictional');",
        )
        .unwrap();
        drop(db);
        path
    }

    fn release(&self) -> PathBuf {
        let path = self.0.join("release.json");
        fs::write(
            &path,
            json!({"schema_version":1,"commit":"a".repeat(40),
            "manifest_sha256":"b".repeat(64)})
            .to_string(),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        path
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn selected(database: &str, release: Option<&Path>) -> ProcessSelectedReadStartup {
    select_startup(|name| match name {
        DATABASE => Some(OsString::from(database)),
        RELEASE => release.map(|p| p.as_os_str().to_owned()),
        _ => panic!("unexpected non-secret selection"),
    })
    .unwrap()
}

// This observation is possible only in this test module, after creating the
// actual private fixture files/ancestors. It is not a production validator
// or a way for a caller to assert ownership of arbitrary paths.
fn fixture_path(absolute: &Path) -> ValidatedPath {
    ValidatedPath {
        absolute: absolute.to_owned(),
        ancestors_and_file: inspect_path(absolute).unwrap(),
    }
}

fn proof<'a>(
    selection: &'a ProcessSelectedReadStartup,
    database: &Path,
    cwd: Option<&Path>,
    release: Option<&Path>,
) -> TrustedStartupProvenance<'a> {
    TrustedStartupProvenance {
        selection,
        working_directory: cwd.map(Path::to_owned),
        database: fixture_path(database),
        release: release.map(fixture_path),
    }
}

fn unverified(opened: &PrivateOpenedStartup) {
    assert_eq!(opened.dependency_state(), ReadDependencyState::Unverified);
    assert_eq!(
        opened.dependencies().dependency_state(),
        ReadDependencyState::Unverified
    );
    assert_eq!(
        opened.diagnostic().dependency_state(),
        ReadDependencyState::Unverified
    );
    assert_eq!(
        opened.diagnostic().missing(),
        &[
            ReadCoreRequirement::StoreAndSchema,
            ReadCoreRequirement::AdmissionBoundary,
            ReadCoreRequirement::SameStoreReadEffects,
        ]
    );
}

#[test]
fn actual_owned_readonly_open_and_optional_release_never_certify_core() {
    let dir = Fixture::new();
    let db = dir.database("fixture.sqlite");
    let before = fs::read(&db).unwrap();
    // Legacy absent release selects /opt/... but no proof was provided for
    // that optional path. Never inspect it in this fixture.
    let config = selected(db.to_str().unwrap(), None);
    let opened = compose_startup(&config, Some(proof(&config, &db, None, None))).unwrap();
    unverified(&opened);
    assert!(opened
        .dependencies()
        .store()
        .connection
        .is_readonly("main")
        .unwrap());
    assert_eq!(
        opened.dependencies().runtime_identity().public_fields()["verified"],
        false
    );
    assert_eq!(fs::read(&db).unwrap(), before);
    drop(opened);

    let release = dir.release();
    // Legacy relative selection remains relative in config. The trusted
    // working directory witness resolves it without reading/changing cwd.
    let config = selected("fixture.sqlite", Some(Path::new("release.json")));
    assert_eq!(config.config().database_path(), Path::new("fixture.sqlite"));
    let opened = compose_startup(
        &config,
        Some(proof(&config, &db, Some(&dir.0), Some(&release))),
    )
    .unwrap();
    unverified(&opened);
    assert_eq!(
        opened.dependencies().runtime_identity().public_fields()["verified"],
        true
    );
    assert_eq!(fs::read(&db).unwrap(), before);

    // Optional release proof mismatch skips the metadata (not DB open).
    let optional =
        compose_startup(&config, Some(proof(&config, &db, Some(&dir.0), Some(&db)))).unwrap();
    unverified(&optional);
    assert_eq!(
        optional.dependencies().runtime_identity().public_fields()["verified"],
        false
    );
}

#[test]
fn absent_mismatched_uncustodied_unsafe_or_changed_path_refuses_before_success() {
    let dir = Fixture::new();
    let db = dir.database("fixture.sqlite");
    let config = selected(db.to_str().unwrap(), Some(Path::new("")));
    assert!(matches!(
        compose_startup(&config, None),
        Err(StartupCompositionError::ProvenanceUnavailable)
    ));
    let same_text = selected(db.to_str().unwrap(), Some(Path::new("")));
    assert!(matches!(
        compose_startup(&same_text, Some(proof(&config, &db, None, None))),
        Err(StartupCompositionError::SelectionMismatch)
    ));

    let relative = selected("fixture.sqlite", Some(Path::new("")));
    assert!(matches!(
        compose_startup(&relative, Some(proof(&relative, &db, None, None))),
        Err(StartupCompositionError::WorkingDirectoryUnavailable)
    ));
    let traversal = selected("../fixture.sqlite", Some(Path::new("")));
    assert!(matches!(
        compose_startup(&traversal, Some(proof(&traversal, &db, Some(&dir.0), None))),
        Err(StartupCompositionError::UnsafePath)
    ));
    let memory = selected(":memory:", Some(Path::new("")));
    assert!(matches!(
        compose_startup(&memory, Some(proof(&memory, &db, Some(&dir.0), None))),
        Err(StartupCompositionError::UnsafePath)
    ));

    let alias = dir.0.join("alias");
    symlink(&dir.0, &alias).unwrap();
    let alias_db = alias.join("fixture.sqlite");
    let selected_alias = selected(alias_db.to_str().unwrap(), Some(Path::new("")));
    let mut fake = proof(&selected_alias, &db, None, None);
    fake.database.absolute = alias_db;
    assert!(matches!(
        compose_startup(&selected_alias, Some(fake)),
        Err(StartupCompositionError::UnsafePath)
    ));

    // Same selected path, independently observed prior identity, but the
    // fixture file is replaced before opening. Never open the replacement.
    let stale = proof(&config, &db, None, None);
    fs::rename(&db, dir.0.join("old.sqlite")).unwrap();
    assert_eq!(dir.database("fixture.sqlite"), db);
    assert!(matches!(
        compose_startup(&config, Some(stale)),
        Err(StartupCompositionError::PathIdentityChanged)
    ));
    let missing = proof(&config, &db, None, None);
    fs::remove_file(&db).unwrap();
    assert!(matches!(
        compose_startup(&config, Some(missing)),
        Err(StartupCompositionError::PathUnavailable)
    ));
}
