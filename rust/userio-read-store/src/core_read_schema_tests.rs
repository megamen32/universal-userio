use super::*;
use rusqlite::Connection;
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

fn reference() -> Value {
    serde_json::from_str(include_str!("../tests/fixtures/core_read_schema.json")).unwrap()
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "userio-core-schema-fixture-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
                    }
                    return Self(path);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("fixture directory: {error}"),
            }
        }
    }

    fn database(&self, changes: &str) -> PathBuf {
        let path = self.0.join("fixture.sqlite");
        let db = Connection::open(&path).unwrap();
        for table in reference().as_array().unwrap() {
            db.execute_batch(table["ddl"].as_str().unwrap()).unwrap();
        }
        db.execute_batch(changes).unwrap();
        drop(db);
        path
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn required_metadata_matches_exact_python_fixture_and_readonly_file_is_unchanged() {
    let fixture = reference();
    let tables = fixture.as_array().unwrap();
    assert_eq!(tables.len(), REQUIRED.len());
    for (expected, &(table, rowid, columns)) in tables.iter().zip(REQUIRED) {
        assert_eq!(expected["table"], table.name());
        assert_eq!(expected["requires_rowid"], rowid);
        assert_eq!(expected["columns"], serde_json::to_value(columns).unwrap());
    }
    let f = Fixture::new();
    let path = f.database("");
    let before = fs::read(&path).unwrap();
    let store = ReadStore::open_read_only(&path).unwrap();
    assert!(store
        .inspect_core_read_schema()
        .unwrap()
        .issues()
        .is_empty());
    drop(store);
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn missing_table_column_type_and_primary_key_are_typed_facts() {
    let changed = [
        (
            "DROP TABLE user_preferences",
            ReadSchemaIssue::MissingTable(UserPreferences),
        ),
        (
            "ALTER TABLE messages DROP COLUMN provider_read",
            ReadSchemaIssue::MissingColumn(Messages, "provider_read"),
        ),
        (
            "DROP TABLE user_preferences;
             CREATE TABLE user_preferences(user_id TEXT NOT NULL, key TEXT NOT NULL,
             value INTEGER NOT NULL, PRIMARY KEY(user_id,key));",
            ReadSchemaIssue::IncompatibleColumn(UserPreferences, "value"),
        ),
    ];
    for (sql, issue) in changed {
        let f = Fixture::new();
        let path = f.database(sql);
        let before = fs::read(&path).unwrap();
        let store = ReadStore::open_read_only(&path).unwrap();
        assert_eq!(store.inspect_core_read_schema().unwrap().issues(), &[issue]);
        drop(store);
        assert_eq!(fs::read(path).unwrap(), before);
    }
    let f = Fixture::new();
    let path = f.database(
        "DROP TABLE user_preferences;
         CREATE TABLE user_preferences(user_id TEXT NOT NULL, key TEXT NOT NULL,
         value TEXT NOT NULL);",
    );
    let store = ReadStore::open_read_only(&path).unwrap();
    assert_eq!(
        store.inspect_core_read_schema().unwrap().issues(),
        &[
            ReadSchemaIssue::IncompatibleColumn(UserPreferences, "user_id"),
            ReadSchemaIssue::IncompatibleColumn(UserPreferences, "key"),
        ]
    );
}

#[test]
fn workspace_event_query_dependencies_are_required_structural_facts() {
    for (sql, issue) in [
        ("DROP TABLE workspace_events", ReadSchemaIssue::MissingTable(WorkspaceEvents)),
        ("ALTER TABLE workspace_events DROP COLUMN eligible", ReadSchemaIssue::MissingColumn(WorkspaceEvents, "eligible")),
        ("ALTER TABLE messages DROP COLUMN sender", ReadSchemaIssue::MissingColumn(Messages, "sender")),
        ("ALTER TABLE messages DROP COLUMN sender_is_bot", ReadSchemaIssue::MissingColumn(Messages, "sender_is_bot")),
        ("ALTER TABLE conversations DROP COLUMN route_id", ReadSchemaIssue::MissingColumn(Conversations, "route_id")),
        (
            "DROP TABLE workspace_events; CREATE TABLE workspace_events(seq TEXT PRIMARY KEY,user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,eligible INTEGER NOT NULL);",
            ReadSchemaIssue::IncompatibleColumn(WorkspaceEvents, "seq"),
        ),
    ] {
        let f = Fixture::new();
        let path = f.database(sql);
        let before = fs::read(&path).unwrap();
        let store = ReadStore::open_read_only(&path).unwrap();
        assert_eq!(store.inspect_core_read_schema().unwrap().issues(), &[issue]);
        drop(store);
        assert_eq!(fs::read(path).unwrap(), before);
    }
}

#[test]
fn extra_primary_key_member_is_incompatible() {
    // Metadata-only; the required column ordinals and declarations are unchanged.
    let f = Fixture::new();
    let path = f.database(
        "DROP TABLE user_preferences;
         CREATE TABLE user_preferences(user_id TEXT NOT NULL, key TEXT NOT NULL,
           value TEXT NOT NULL, version INTEGER NOT NULL, PRIMARY KEY(user_id,key,version));",
    );
    let before = fs::read(&path).unwrap();
    let store = ReadStore::open_read_only(&path).unwrap();
    assert_eq!(
        store.inspect_core_read_schema().unwrap().issues(),
        &[ReadSchemaIssue::IncompatibleTable(UserPreferences)]
    );
    drop(store);
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn explicit_column_collation_is_incompatible_even_with_binary_pk_index() {
    // Metadata-only counterexamples: same declarations, PK order and
    // nullability, but different owner equality semantics. Do not select or
    // insert any user preference rows.
    for sql in [
        "DROP TABLE user_preferences;
         CREATE TABLE user_preferences(user_id TEXT COLLATE NOCASE NOT NULL,
           key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(user_id,key));",
        "DROP TABLE user_preferences;
         CREATE TABLE user_preferences(user_id TEXT COLLATE RTRIM NOT NULL,
           key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(user_id COLLATE BINARY,key));",
    ] {
        let f = Fixture::new();
        let path = f.database(sql);
        let before = fs::read(&path).unwrap();
        let store = ReadStore::open_read_only(&path).unwrap();
        assert_eq!(
            store.inspect_core_read_schema().unwrap().issues(),
            &[ReadSchemaIssue::IncompatibleTable(UserPreferences)]
        );
        drop(store);
        assert_eq!(fs::read(path).unwrap(), before);
    }
}

#[test]
fn view_temp_shadow_and_missing_implicit_rowid_are_incompatible() {
    let f = Fixture::new();
    let path = f.database(
        "DROP TABLE user_preferences;
        CREATE VIEW user_preferences AS SELECT '' user_id,'' key,'' value;",
    );
    let store = ReadStore::open_read_only(&path).unwrap();
    assert_eq!(
        store.inspect_core_read_schema().unwrap().issues(),
        &[ReadSchemaIssue::IncompatibleTable(UserPreferences)]
    );

    let f = Fixture::new();
    let path = f.database("ALTER TABLE messages ADD COLUMN rowid INTEGER;");
    let store = ReadStore::open_read_only(&path).unwrap();
    assert_eq!(
        store.inspect_core_read_schema().unwrap().issues(),
        &[ReadSchemaIssue::IncompatibleTable(Messages)]
    );

    let schema = reference();
    let messages = schema
        .as_array()
        .unwrap()
        .iter()
        .find(|table| table["table"] == "messages")
        .unwrap()["ddl"]
        .as_str()
        .unwrap();
    let f = Fixture::new();
    let path = f.database(&format!(
        "DROP TABLE messages; {} WITHOUT ROWID;",
        messages.trim_end_matches(';')
    ));
    let store = ReadStore::open_read_only(&path).unwrap();
    assert_eq!(
        store.inspect_core_read_schema().unwrap().issues(),
        &[ReadSchemaIssue::IncompatibleTable(Messages)]
    );

    let f = Fixture::new();
    let store = ReadStore::open_read_only(&f.database("")).unwrap();
    store
        .connection
        .execute_batch("CREATE TEMP TABLE user_preferences(user_id TEXT);")
        .unwrap();
    assert_eq!(
        store.inspect_core_read_schema().unwrap().issues(),
        &[ReadSchemaIssue::IncompatibleTable(UserPreferences)]
    );
}

#[test]
fn writable_or_unreadable_main_is_not_a_missing_schema_report() {
    let writable = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    assert_eq!(
        writable.inspect_core_read_schema().err(),
        Some(ReadSchemaUnavailable::MainNotReadOnly)
    );
    let f = Fixture::new();
    let malformed = f.0.join("malformed.sqlite");
    fs::write(&malformed, b"synthetic invalid SQLite file").unwrap();
    let store = ReadStore::open_read_only(&malformed).unwrap();
    assert_eq!(
        store.inspect_core_read_schema().err(),
        Some(ReadSchemaUnavailable::MetadataUnavailable)
    );
}
