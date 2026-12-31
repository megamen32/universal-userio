//! Fictional receipt/owner/preferences only. No authorization grant,
//! service startup, route, real credential or production database.
use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::ConfiguredOwnerError,
};
use rusqlite::Connection;

fn fixture(owner_id: &str, extra: &str) -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE settings(key TEXT,value TEXT);
         CREATE TABLE users(id TEXT,username TEXT,role TEXT);",
        )
        .unwrap();
    connection
        .execute_batch(include_str!(
            "../tests/fixtures/owner_capability_preferences.sql"
        ))
        .unwrap();
    connection
        .execute(
            "INSERT INTO settings VALUES('service_owner_user_id',?1)",
            [owner_id],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO users VALUES(?1,'fictional display','owner')",
            [owner_id],
        )
        .unwrap();
    connection.execute_batch(extra).unwrap();
    connection.execute_batch("PRAGMA query_only=ON;").unwrap();
    ReadStore { connection }
}

fn receipt(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    let matched = configured_service_match(
        "Bearer fictional-capability-fixture",
        "fictional-capability-fixture",
    )
    .unwrap()
    .unwrap();
    store.observe_configured_owner(matched).unwrap()
}

fn mutate_fixture(store: &ReadStore, change: &str) {
    store
        .connection
        .execute_batch("PRAGMA query_only=OFF;")
        .unwrap();
    store.connection.execute_batch(change).unwrap();
    store
        .connection
        .execute_batch("PRAGMA query_only=ON;")
        .unwrap();
}

#[test]
fn legacy_display_projection_with_verified_same_store_and_fixed_keys() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/owner_capability_preferences.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let owner_id = case["owner"].as_str().unwrap();
        let store = fixture(owner_id, "");
        let verified = receipt(&store);
        let before: i64 = store
            .connection
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap();
        let observation = store.observe_configured_capabilities(&verified).unwrap();
        let values = observation.current_values().unwrap();
        assert_eq!(
            json!({
                "read":values.read(), "subscribe":values.subscribe(),
                "download":values.download(), "send":values.send()
            }),
            case["capabilities"]
        );
        let after: i64 = store
            .connection
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap();
        assert_eq!(after, before);
    }
}

#[test]
fn wrong_store_stale_owner_and_changed_preferences_refused() {
    let store = fixture("fixture-all-off", "");
    let other_same_values = fixture("fixture-all-off", "");
    let verified = receipt(&store);
    assert!(matches!(
        other_same_values.observe_configured_capabilities(&verified),
        Err(ConfiguredCapabilityError::Owner(
            ConfiguredOwnerError::StoreMismatch
        ))
    ));
    let observation = store.observe_configured_capabilities(&verified).unwrap();
    assert!(!observation.current_values().unwrap().read());
    mutate_fixture(&store, "UPDATE user_preferences SET value='1' WHERE user_id='fixture-all-off' AND key='capability:read';");
    assert!(matches!(
        observation.current_values(),
        Err(ConfiguredCapabilityError::PreferencesChanged)
    ));
    let next = store.observe_configured_capabilities(&verified).unwrap();
    assert!(next.current_values().unwrap().read());
    mutate_fixture(
        &store,
        "UPDATE users SET username='different fictional name';",
    );
    assert!(matches!(
        next.current_values(),
        Err(ConfiguredCapabilityError::Owner(
            ConfiguredOwnerError::OwnerChanged
        ))
    ));
    assert!(matches!(
        store.observe_configured_capabilities(&verified),
        Err(ConfiguredCapabilityError::Owner(
            ConfiguredOwnerError::OwnerChanged
        ))
    ));
}

#[test]
fn malformed_duplicate_unavailable_preferences_never_observe_positive_facts() {
    for change in [
        "DROP TABLE user_preferences;",
        "DROP TABLE user_preferences; CREATE VIEW user_preferences AS SELECT 'fixture-all-off' AS user_id,'capability:read' AS key,'1' AS value;",
        "DROP TABLE user_preferences; CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT); INSERT INTO user_preferences VALUES ('fixture-all-off','capability:read','1'),('fixture-all-off','capability:read','0');",
        "DROP TABLE user_preferences; CREATE TABLE user_preferences(user_id INTEGER NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(user_id,key));",
        "DROP TABLE user_preferences; CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT,PRIMARY KEY(user_id,key));",
        "DROP TABLE user_preferences; CREATE TABLE user_preferences(user_id TEXT COLLATE NOCASE NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(user_id,key));",
        "DROP TABLE user_preferences; CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,other TEXT NOT NULL,PRIMARY KEY(user_id,key,other));",

        "UPDATE user_preferences SET value=X'00' WHERE user_id='fixture-all-off' AND key='capability:read';",
        "CREATE TEMP TABLE user_preferences(user_id TEXT,key TEXT,value TEXT);",
    ] {
        let store = fixture("fixture-all-off", change);
        let verified = receipt(&store);
        assert!(store.observe_configured_capabilities(&verified).is_err(), "{change}");
    }
    let store = fixture("fixture-all-off", "");
    let verified = receipt(&store);
    store
        .connection
        .execute_batch("PRAGMA query_only=OFF;")
        .unwrap();
    assert!(matches!(
        store.observe_configured_capabilities(&verified),
        Err(ConfiguredCapabilityError::Owner(
            ConfiguredOwnerError::ReadOnlyRequired
        ))
    ));
}

#[test]
fn exact_owner_case_isolation_does_not_infer_rows() {
    let store = fixture("fixture-all-off", "");
    let verified = receipt(&store);
    mutate_fixture(
        &store,
        "INSERT INTO user_preferences VALUES('fixture-all-OFF','capability:read','1',0);",
    );
    assert!(!store
        .observe_configured_capabilities(&verified)
        .unwrap()
        .current_values()
        .unwrap()
        .read());
}

#[test]
fn exact_configured_preferences_share_only_the_actual_owner_snapshot() {
    let store = fixture("fixture-all-off", "");
    let other = fixture("fixture-all-off", "");
    let verified = receipt(&store);
    let snapshot = store.connection.unchecked_transaction().unwrap();
    let values = store
        .configured_capabilities_in_snapshot(&verified, &snapshot)
        .unwrap();
    assert!(!values.read());
    let wrong = other.connection.unchecked_transaction().unwrap();
    assert!(store
        .configured_capabilities_in_snapshot(&verified, &wrong)
        .is_err());
    wrong.rollback().unwrap();
    snapshot.rollback().unwrap();
    mutate_fixture(&store, "UPDATE user_preferences SET value='1' WHERE user_id='fixture-all-off' AND key='capability:read';");
    let snapshot = store.connection.unchecked_transaction().unwrap();
    assert!(store
        .configured_capabilities_in_snapshot(&verified, &snapshot)
        .unwrap()
        .read());
    snapshot.rollback().unwrap();
}
