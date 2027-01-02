use super::super::{select_startup, DATABASE, IMAGE_MODEL, RELEASE, TEXT_MODEL};
use super::*;
#[path = "read_runtime_reading_preference_tests.rs"]
mod reading_preference;
#[path = "read_runtime_analysis_policy_tests.rs"]
mod analysis_policy;
#[path = "read_configured_metadata_tests.rs"]
pub(in super::super) mod configured_metadata;
use crate::{
    core_read_dependency_plan::ReadCoreRequirement,
    core_read_schema::{ReadSchemaIssue, ReadSchemaTable},
};
use rusqlite::Connection;
use serde_json::json;
use std::{
    ffi::OsString,
    os::unix::fs::{symlink, PermissionsExt},
    sync::atomic::{AtomicU64, Ordering},
};

pub(in super::super) struct Fixture(PathBuf);
impl Fixture {
    pub(in super::super) fn new() -> Self {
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

    pub(in super::super) fn schema_database(&self, name: &str, changes: &str) -> PathBuf {
        let path = self.0.join(name);
        let db = Connection::open(&path).unwrap();
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/core_read_schema.json")).unwrap();
        for table in fixture.as_array().unwrap() {
            db.execute_batch(table["ddl"].as_str().unwrap()).unwrap();
        }
        db.execute_batch(changes).unwrap();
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
        TEXT_MODEL | IMAGE_MODEL => None,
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

#[test]
fn actual_required_schema_is_one_observed_prerequisite_only() {
    let dir = Fixture::new();
    let db = dir.schema_database("core.sqlite", "");
    let before = fs::read(&db).unwrap();
    let config = selected(db.to_str().unwrap(), None);
    let opened = compose_startup(&config, Some(proof(&config, &db, None, None))).unwrap();
    assert!(opened.schema().unwrap().issues().is_empty());
    assert_eq!(
        opened.diagnostic().missing(),
        &[
            ReadCoreRequirement::AdmissionBoundary,
            ReadCoreRequirement::SameStoreReadEffects,
        ]
    );
    assert_eq!(opened.dependency_state(), ReadDependencyState::Unverified);
    assert_eq!(
        opened.diagnostic().dependency_state(),
        ReadDependencyState::Unverified
    );
    let connection = &opened.dependencies().store().connection;
    assert!(connection.is_readonly("main").unwrap());
    assert!(connection
        .query_row("PRAGMA query_only", [], |r| r.get::<_, bool>(0))
        .unwrap());
    assert!(connection
        .execute_batch("CREATE TEMP TABLE forbidden(value TEXT);")
        .is_err());
    drop(opened);
    assert_eq!(fs::read(&db).unwrap(), before);

    // Low-level open alone is not the selected private query-only witness.
    let unbound_config = selected(db.to_str().unwrap(), Some(Path::new("")));
    let unbound =
        crate::read_startup_dependencies::open_read_dependencies(unbound_config.config()).unwrap();
    assert_eq!(
        observe_selected_core_schema(&unbound),
        Err(ReadSchemaUnavailable::MetadataUnavailable)
    );
}

#[test]
fn missing_or_incompatible_required_schema_keeps_store_requirement_missing() {
    let dir = Fixture::new();
    for (name, change, expected) in [
        ("missing.sqlite", "DROP TABLE user_preferences", ReadSchemaIssue::MissingTable(ReadSchemaTable::UserPreferences)),
        ("collation.sqlite", "DROP TABLE user_preferences; CREATE TABLE user_preferences(user_id TEXT COLLATE NOCASE NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(user_id,key));", ReadSchemaIssue::IncompatibleTable(ReadSchemaTable::UserPreferences)),
    ] {
        let db = dir.schema_database(name,change);
        let before = fs::read(&db).unwrap();
        let config = selected(db.to_str().unwrap(),Some(Path::new("")));
        let opened = compose_startup(&config,Some(proof(&config,&db,None,None))).unwrap();
        assert_eq!(opened.schema().unwrap().issues(), &[expected]);
        unverified(&opened);
        drop(opened);
        assert_eq!(fs::read(&db).unwrap(),before);
    }
}

#[test]
fn same_proof_opened_schema_snapshot_enters_private_service_without_authority_or_ready() {
    use crate::{owner_read_router::OwnerGetReply, workspace_chat_policy::ReadCapabilityFact};
    let dir = Fixture::new();
    for (name, change, expected_issue) in [
        ("service-core.sqlite", "", None),
        ("service-missing.sqlite", "DROP TABLE user_preferences", Some(ReadSchemaIssue::MissingTable(ReadSchemaTable::UserPreferences))),
        ("service-incompatible.sqlite",
            "DROP TABLE user_preferences; CREATE TABLE user_preferences(user_id TEXT COLLATE NOCASE NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(user_id,key));",
            Some(ReadSchemaIssue::IncompatibleTable(ReadSchemaTable::UserPreferences))),
    ] {
        let db = dir.schema_database(name, change);
        let before = fs::read(&db).unwrap();
        // Keep the legacy absent-only release selection, but supply no path
        // witness for it. It must remain unavailable, not a core prerequisite.
        let config = selected(db.to_str().unwrap(), None);
        let startup = compose_startup(&config, Some(proof(&config,&db,None,None))).unwrap();
        let issues = startup.schema().unwrap().issues();
        if let Some(issue) = expected_issue {
            assert_eq!(issues, &[issue]);
            assert_eq!(startup.diagnostic().missing(), &[
                ReadCoreRequirement::StoreAndSchema,
                ReadCoreRequirement::AdmissionBoundary,
                ReadCoreRequirement::SameStoreReadEffects,
            ]);
        } else {
            assert!(issues.is_empty());
            assert_eq!(startup.diagnostic().missing(), &[
                ReadCoreRequirement::AdmissionBoundary,
                ReadCoreRequirement::SameStoreReadEffects,
            ]);
        }
        assert_eq!(startup.dependency_state(), ReadDependencyState::Unverified);
        assert_eq!(startup.dependencies().runtime_identity().public_fields()["verified"], false);
        assert_eq!(startup.diagnostic().dependency_state(), ReadDependencyState::Unverified);

        // Move the existing owned dependencies into the existing private
        // service assembly; no second configuration, DB open, or authority.
        // Query_only is connection-local and thus witnesses that the same
        // selected startup connection still backs the service.
        // Connection-local cache setting witnesses ownership handoff rather
        // than merely opening another readonly handle to the same path.
        startup.dependencies().store().connection.execute_batch("PRAGMA cache_size=37;").unwrap();
        let runtime = startup.into_read_runtime().unwrap();
        let service = runtime.service();
        assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
        assert_eq!(runtime.schema().unwrap().issues(), expected_issue.as_slice());
        assert_eq!(runtime.diagnostic().dependency_state(), ReadDependencyState::Unverified);
        assert_eq!(service.dependency_state(), ReadDependencyState::Unverified);
        assert_eq!(service.store().connection.query_row("PRAGMA cache_size", [], |r| r.get::<_,i64>(0)).unwrap(),37);
        let connection = &service.store().connection;
        assert!(connection.is_readonly("main").unwrap());
        assert!(connection.query_row("PRAGMA query_only", [], |r| r.get::<_,bool>(0)).unwrap());
        let main: String = connection.query_row(
            "SELECT file FROM pragma_database_list WHERE name='main'", [], |r| r.get(0)
        ).unwrap();
        assert_eq!(Path::new(&main), db.as_path());

        // Both actual concrete owner dependencies and optional runtime
        // metadata remain inaccessible without the existing verified fact.
        // No new principal, read permission, or effect receipt is fabricated.
        for target in ["/v1/conversations", "/v1/accounts", "/v1/runtime", "/readyz"] {
            assert!(matches!(
                service.serve_concrete_owner_reads("GET", target, None, ReadCapabilityFact::Unverified),
                OwnerGetReply::Handled { status: 503, body }
                    if body == json!({"error":"read service unavailable"})
            ), "{target}");
        }
        drop(runtime);
        assert_eq!(fs::read(&db).unwrap(), before);
    }
}

#[test]
fn runtime_composition_requires_existing_exact_proof_and_rejects_lost_query_only() {
    let dir = Fixture::new();
    let db = dir.database("handoff.sqlite");
    let other = dir.database("other.sqlite");
    let original = fs::read(&db).unwrap();
    let config = selected(db.to_str().unwrap(), Some(Path::new("")));
    let separate = selected(db.to_str().unwrap(), Some(Path::new("")));
    assert!(matches!(
        compose_read_runtime(&config, None),
        Err(StartupCompositionError::ProvenanceUnavailable)
    ));
    assert!(matches!(
        compose_read_runtime(&config, Some(proof(&separate, &db, None, None))),
        Err(StartupCompositionError::SelectionMismatch)
    ));
    assert!(matches!(
        compose_read_runtime(&config, Some(proof(&config, &other, None, None))),
        Err(StartupCompositionError::SelectionMismatch)
    ));
    let runtime = compose_read_runtime(&config, Some(proof(&config, &db, None, None))).unwrap();
    assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
    let conn = &runtime.service().store().connection;
    assert!(conn.is_readonly("main").unwrap());
    assert!(conn
        .query_row("PRAGMA query_only", [], |row| row.get::<_, bool>(0))
        .unwrap());
    assert!(conn
        .execute_batch("CREATE TEMP TABLE must_not_write (v TEXT);")
        .is_err());
    drop(runtime);
    let startup = compose_startup(&config, Some(proof(&config, &db, None, None))).unwrap();
    startup
        .dependencies()
        .store()
        .connection
        .execute_batch("PRAGMA query_only=OFF;")
        .unwrap();
    assert!(matches!(
        startup.into_read_runtime(),
        Err(StartupCompositionError::QueryOnlyUnavailable)
    ));
    let startup = compose_startup(&config, Some(proof(&config, &db, None, None))).unwrap();
    // Only an in-memory synthetic attachment; the selected disk file is never
    // written. Handoff must not carry a second unexpected database.
    startup
        .dependencies()
        .store()
        .connection
        .execute_batch("ATTACH DATABASE ':memory:' AS fixture_attachment;")
        .unwrap();
    assert!(matches!(
        startup.into_read_runtime(),
        Err(StartupCompositionError::OpenedPathMismatch)
    ));
    assert_eq!(fs::read(&db).unwrap(), original);
}

#[test]
fn opaque_read_ticket_preserves_verified_request_and_exact_runtime() {
    use crate::{
        verified_read_admission::{
            VerifiedCapabilityMask, VerifiedOuterRefusal, VerifiedOwnerTarget, VerifiedReadDecision,
        },
        AdmittedOwner,
    };
    let dir = Fixture::new();
    let db = dir.database("opaque.sqlite");
    let other_db = dir.database("foreign.sqlite");
    let before = fs::read(&db).unwrap();
    let config = selected(db.to_str().unwrap(), Some(Path::new("")));
    let other = selected(other_db.to_str().unwrap(), Some(Path::new("")));
    let runtime = compose_read_runtime(&config, Some(proof(&config, &db, None, None))).unwrap();
    // Even another valid custody-opened handle to the same file is distinct.
    let same_file = compose_read_runtime(&config, Some(proof(&config, &db, None, None))).unwrap();
    let foreign = compose_read_runtime(&other, Some(proof(&other, &other_db, None, None))).unwrap();
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let fact = || {
        VerifiedRawReadFact::from_existing_authority(
            "GET",
            "/v1/runtime",
            VerifiedReadDecision::DirectOwner {
                owner: &owner,
                capabilities: VerifiedCapabilityMask {
                    read: false,
                    send: false,
                    download: false,
                },
                target: VerifiedOwnerTarget::Runtime,
            },
        )
    };

    assert_eq!(
        runtime.serve_verified(None),
        NativeReadReply {
            status: 503,
            body: json!({"error":"read service unavailable"}),
        }
    );
    let ticket = runtime.bind_verified_request(fact());
    assert_eq!(
        same_file.serve_verified(Some(ticket)),
        NativeReadReply {
            status: 403,
            body: json!({"error":"forbidden"}),
        }
    );
    let ticket = runtime.bind_verified_request(fact());
    assert_eq!(
        foreign.serve_verified(Some(ticket)),
        NativeReadReply {
            status: 403,
            body: json!({"error":"forbidden"}),
        }
    );
    let ticket = runtime.bind_verified_request(fact());
    assert_eq!(
        runtime.serve_verified(Some(ticket)),
        NativeReadReply {
            status: 200,
            body: json!({"schema_version":1,"commit":null,"manifest_sha256":null,"verified":false}),
        }
    );
    // The existing verified refusal is passed intact; a ticket itself is not
    // an owner grant. Duplicate consumption is rejected by the compile-fail
    // doctest on NativeVerifiedReadRequest (neither Clone nor Copy).
    let refused = VerifiedRawReadFact::from_existing_authority(
        "GET",
        "/v1/runtime",
        VerifiedReadDecision::Refused(VerifiedOuterRefusal::Unauthorized),
    );
    assert_eq!(
        runtime.serve_verified(Some(runtime.bind_verified_request(refused))),
        NativeReadReply {
            status: 401,
            body: json!({"error":"unauthorized"}),
        }
    );
    let wrong = VerifiedRawReadFact::from_existing_authority(
        "GET",
        "/v1/accounts",
        VerifiedReadDecision::DirectOwner {
            owner: &owner,
            capabilities: VerifiedCapabilityMask {
                read: true,
                send: false,
                download: false,
            },
            target: VerifiedOwnerTarget::Runtime,
        },
    );
    assert_eq!(
        runtime
            .serve_verified(Some(runtime.bind_verified_request(wrong)))
            .status,
        403
    );
    assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
    assert_eq!(fs::read(&db).unwrap(), before);
}

#[test]
fn deployment_selected_process_open_uses_same_readonly_fixture_without_owner() {
    let fixture = Fixture::new();
    let db = fixture.schema_database("process.sqlite", "");
    let before = fs::read(&db).unwrap();
    let selection = selected(db.to_str().unwrap(), None);
    let runtime = selection.open_read_runtime().unwrap();
    assert!(runtime
        .service()
        .store()
        .connection
        .is_readonly("main")
        .unwrap());
    assert_eq!(runtime.serve_verified(None).status, 503);
    drop(runtime);
    assert_eq!(fs::read(&db).unwrap(), before);
    let missing = fixture.0.join("missing.sqlite");
    assert!(selected(missing.to_str().unwrap(), None)
        .open_read_runtime()
        .is_err());
    assert!(!missing.exists());
    let alias = fixture.0.join("substituted.sqlite");
    symlink(&db, &alias).unwrap();
    assert!(selected(alias.to_str().unwrap(), None)
        .open_read_runtime()
        .is_err());
}
