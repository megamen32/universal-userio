//! Private startup composition: explicitly supplied deployment-owned paths,
//! existing read-only SQLite access and bounded optional public identity.
//! No environment, credential, owner seed, migrations, warmup, listeners or
//! provider/admission setup. Opening these paths is not service readiness.
//! The caller owns trust in the configured path and its directory ancestors.
//! Normal SQLite read-only behavior can involve WAL shared-memory sidecars;
//! never change journal mode or force immutable mode that might ignore WAL.

#[cfg(unix)]
use crate::read_process_startup::trusted_composition::ValidatedSelectedStartup;
use crate::{
    context_model_labels::{ModelLabelSnapshotUnavailable, PublicContextModelLabels},
    read_startup_config::{ReadDependencyState, ReadStartupConfig},
    runtime_identity::RuntimeIdentity,
    runtime_identity_file::load_release_identity,
    ReadStore,
};
use std::{fs, path::Path};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReadDependencyError {
    DatabaseUnavailable,
}

/// No public fields or serialization; startup implementation must still
/// provide the existing verified owner boundary and all mandatory effects.
pub(crate) struct OpenedReadDependencies {
    store: ReadStore,
    identity: RuntimeIdentity,
    context_model_labels: Result<PublicContextModelLabels, ModelLabelSnapshotUnavailable>,
}

impl OpenedReadDependencies {
    // Only the retained activated-stage opener supplies this already opened
    // read-only descriptor. No raw path, second SQLite open or release claim.
    pub(crate) fn from_retained_stage(store:ReadStore)->Result<Self,ReadDependencyError> {
        let unavailable=ReadDependencyError::DatabaseUnavailable;
        let db=&store.connection;
        if !db.is_readonly("main").map_err(|_|unavailable)? {return Err(unavailable);}
        db.execute_batch("PRAGMA query_only=ON;").map_err(|_|unavailable)?;
        if !db.query_row("PRAGMA query_only",[],|r|r.get::<_,bool>(0)).map_err(|_|unavailable)? {
            return Err(unavailable);
        }
        Ok(Self {
            store,identity:RuntimeIdentity::default(),
            context_model_labels:crate::read_process_startup::current_public_context_model_labels(),
        })
    }

    pub(crate) fn store(&self) -> &ReadStore {
        &self.store
    }

    pub(crate) fn runtime_identity(&self) -> &RuntimeIdentity {
        &self.identity
    }

    pub(crate) fn context_model_labels(
        &self,
    ) -> Result<&PublicContextModelLabels, ModelLabelSnapshotUnavailable> {
        self.context_model_labels.as_ref().map_err(|error| *error)
    }

    pub(crate) fn dependency_state(&self) -> ReadDependencyState {
        ReadDependencyState::Unverified
    }

    /// Optional public release metadata may lose its trusted path witness
    /// after open. Discard it without making the core store unavailable.
    pub(super) fn discard_release_identity(&mut self) {
        self.identity = RuntimeIdentity::default();
    }
}

// Existing disposable tests exercise the lower-level effect only.
#[cfg(test)]
pub(crate) fn open_read_dependencies(
    config: &ReadStartupConfig,
) -> Result<OpenedReadDependencies, ReadDependencyError> {
    open_paths(
        config,
        config.database_path(),
        config.release_file(),
        |path| {
            ReadStore::open_read_only(path).map_err(|_| ReadDependencyError::DatabaseUnavailable)
        },
    )
}

/// The production selected-path entry accepts only the opaque custody-checked
/// selection from startup composition. No sibling can substitute raw paths.
#[cfg(unix)]
pub(super) fn open_selected_read_dependencies(
    paths: &ValidatedSelectedStartup<'_>,
) -> Result<OpenedReadDependencies, ReadDependencyError> {
    open_paths(
        paths.config(),
        paths.database(),
        paths.release(),
        open_validated_readonly,
    )
}

/// Require SQLite's final-filename symlink check at open, not only the
/// preceding pathname metadata checks. The supported standard Unix VFS is
/// explicit; unavailable VFS/version/open is a refusal, never another open.
/// This does not establish opened descriptor inode/device or mount custody.
#[cfg(unix)]
fn open_validated_readonly(path: &Path) -> Result<ReadStore, ReadDependencyError> {
    use rusqlite::{Connection, OpenFlags};
    use std::time::Duration;

    let unavailable = ReadDependencyError::DatabaseUnavailable;
    if rusqlite::version_number() < 3_031_000 {
        return Err(unavailable);
    }
    let connection = Connection::open_with_flags_and_vfs(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        "unix",
    )
    .map_err(|_| unavailable)?;
    connection
        .busy_timeout(Duration::from_secs(30))
        .map_err(|_| unavailable)?;
    Ok(ReadStore { connection })
}

/// Shared low-level effect, accessible only through verified selection or
/// the disposable cfg(test) direct entry above. No owner/readiness is inferred.
fn open_paths(
    config: &ReadStartupConfig,
    path: &Path,
    release: Option<&Path>,
    open: impl FnOnce(&Path) -> Result<ReadStore, ReadDependencyError>,
) -> Result<OpenedReadDependencies, ReadDependencyError> {
    let unavailable = ReadDependencyError::DatabaseUnavailable;
    let Some(text) = path.to_str() else {
        return Err(unavailable);
    };
    // These are normal on-disk read dependencies, not SQLite URI/memory
    // targets. Check the supplied path only; no directory traversal or
    // discovery, and no retry on failed existing read-only open.
    if text == ":memory:" || text.starts_with("file:") {
        return Err(unavailable);
    }
    let metadata = fs::symlink_metadata(path).map_err(|_| unavailable)?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(unavailable);
    }
    let store = open(path)?;
    if !store
        .connection
        .is_readonly("main")
        .map_err(|_| unavailable)?
    {
        return Err(unavailable);
    }
    // Read a SQLite header/schema fact to catch a file that opened as a
    // descriptor but is not a readable database. No user/credential row read,
    // no schema creation/checkpoint/PRAGMA assignment or required-schema claim.
    let _: i64 = store
        .connection
        .query_row("PRAGMA schema_version", [], |row| row.get(0))
        .map_err(|_| unavailable)?;
    let identity = release.map(load_release_identity).unwrap_or_default();
    Ok(OpenedReadDependencies {
        store,
        identity,
        context_model_labels: config.context_model_labels().cloned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let path = std::env::temp_dir().join(format!(
                    "userio-read-deps-fixture-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(error) => panic!("fixture directory: {error}"),
                }
            }
        }
        fn database(&self) -> PathBuf {
            let path = self.0.join("fixture.sqlite");
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE fixture(value TEXT); INSERT INTO fixture VALUES('synthetic');",
                )
                .unwrap();
            drop(connection);
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn config(db: &std::path::Path, release: Option<&std::path::Path>) -> ReadStartupConfig {
        ReadStartupConfig::parse(db.to_str(), release.and_then(std::path::Path::to_str)).unwrap()
    }

    #[test]
    fn model_labels_are_owned_by_opened_dependencies_without_readiness_transition() {
        use crate::context_model_labels::TrustedPublicModelLabelSnapshot;
        let fixture = Fixture::new();
        let db = fixture.database();
        let configured = ReadStartupConfig::parse_with_model_labels(
            db.to_str(),
            Some(""),
            TrustedPublicModelLabelSnapshot::Known {
                text: Some(" fixture-text "),
                image: None,
            },
        )
        .unwrap();
        let opened = open_read_dependencies(&configured).unwrap();
        drop(configured);
        let labels = opened.context_model_labels().unwrap();
        assert_eq!(labels.text(), "fixture-text");
        assert_eq!(labels.image(), "MiniMax-M3.1-Flash");
        assert_eq!(opened.dependency_state(), ReadDependencyState::Unverified);

        let absent = ReadStartupConfig::parse(db.to_str(), Some("")).unwrap();
        let opened = open_read_dependencies(&absent).unwrap();
        assert_eq!(
            opened.context_model_labels(),
            Err(ModelLabelSnapshotUnavailable)
        );
        assert_eq!(opened.dependency_state(), ReadDependencyState::Unverified);
    }

    #[test]
    fn actual_synthetic_readonly_database_and_missing_release_still_unverified() {
        let f = Fixture::new();
        let db = f.database();
        let before = fs::read(&db).unwrap();
        let opened = open_read_dependencies(&config(&db, Some(&f.0.join("missing.json")))).unwrap();
        assert!(opened.store().connection.is_readonly("main").unwrap());
        let value: String = opened
            .store()
            .connection
            .query_row("SELECT value FROM fixture", [], |row| row.get(0))
            .unwrap();
        assert_eq!(value, "synthetic");
        assert!(opened
            .store()
            .connection
            .execute("DELETE FROM fixture", [])
            .is_err());
        assert_eq!(opened.runtime_identity(), &RuntimeIdentity::default());
        assert_eq!(opened.dependency_state(), ReadDependencyState::Unverified);
        drop(opened);
        assert_eq!(fs::read(&db).unwrap(), before);
    }

    #[cfg(unix)]
    #[test]
    fn exact_public_release_fact_does_not_make_service_ready() {
        use serde_json::json;
        use std::{fs::Permissions, os::unix::fs::PermissionsExt};
        let f = Fixture::new();
        let db = f.database();
        let release = f.0.join("release.json");
        let body =
            json!({"schema_version":1,"commit":"a".repeat(40),"manifest_sha256":"b".repeat(64)});
        fs::write(&release, body.to_string()).unwrap();
        fs::set_permissions(&release, Permissions::from_mode(0o644)).unwrap();
        let opened = open_read_dependencies(&config(&db, Some(&release))).unwrap();
        let mut expected = body;
        expected["verified"] = json!(true);
        assert_eq!(opened.runtime_identity().public_fields(), expected);
        assert_eq!(opened.dependency_state(), ReadDependencyState::Unverified);
        drop(opened);
        fs::set_permissions(&release, Permissions::from_mode(0o600)).unwrap();
        let opened = open_read_dependencies(&config(&db, Some(&release))).unwrap();
        assert_eq!(opened.runtime_identity(), &RuntimeIdentity::default());
    }

    #[test]
    fn missing_empty_corrupt_or_special_database_not_created_or_admitted() {
        let f = Fixture::new();
        let missing = f.0.join("missing.sqlite");
        let empty = f.0.join("empty.sqlite");
        let corrupt = f.0.join("corrupt.sqlite");
        fs::write(&empty, []).unwrap();
        fs::write(&corrupt, b"synthetic not sqlite").unwrap();
        for path in [&missing, &empty, &corrupt, &f.0] {
            let got = open_read_dependencies(&config(path, Some(&f.0.join("missing.json"))));
            assert_eq!(got.err(), Some(ReadDependencyError::DatabaseUnavailable));
        }
        assert!(!missing.exists());
        assert_eq!(fs::metadata(&empty).unwrap().len(), 0);
        assert_eq!(fs::read(&corrupt).unwrap(), b"synthetic not sqlite");
        for name in [":memory:", "file:fixture?mode=memory"] {
            let cfg = ReadStartupConfig::parse(Some(name), Some("")).unwrap();
            assert_eq!(
                open_read_dependencies(&cfg).err(),
                Some(ReadDependencyError::DatabaseUnavailable)
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn actual_validated_sqlite_open_refuses_symlink_without_path_precheck() {
        use std::os::unix::fs::symlink;
        let f = Fixture::new();
        let db = f.database().canonicalize().unwrap();
        let before = fs::read(&db).unwrap();
        let link = db.with_file_name("substituted.sqlite");
        symlink(&db, &link).unwrap();

        // Directly call the actual opener, bypassing only fixture metadata
        // prechecks to exercise SQLite's final-filename symlink refusal.
        assert_eq!(
            open_validated_readonly(&link).err(),
            Some(ReadDependencyError::DatabaseUnavailable)
        );
        if rusqlite::version_number() < 3_031_000 {
            assert_eq!(
                open_validated_readonly(&db).err(),
                Some(ReadDependencyError::DatabaseUnavailable)
            );
        } else {
            let opened = open_validated_readonly(&db).unwrap();
            assert!(opened.connection.is_readonly("main").unwrap());
            assert_eq!(
                opened
                    .connection
                    .query_row("SELECT value FROM fixture", [], |row| row
                        .get::<_, String>(0))
                    .unwrap(),
                "synthetic"
            );
            assert!(opened
                .connection
                .execute("DELETE FROM fixture", [])
                .is_err());
            drop(opened);
        }
        assert_eq!(fs::read(&db).unwrap(), before);
    }

    #[cfg(unix)]
    #[test]
    fn final_database_symlink_refused() {
        use std::os::unix::fs::symlink;
        let f = Fixture::new();
        let db = f.database();
        let link = f.0.join("link.sqlite");
        symlink(db, &link).unwrap();
        let got = open_read_dependencies(&config(&link, Some(&f.0.join("missing.json"))));
        assert_eq!(got.err(), Some(ReadDependencyError::DatabaseUnavailable));
    }
}
