use super::*;
use crate::configured_auth_match::configured_service_match;
use rusqlite::Connection;

const FIXTURE_MATCH: &str = "fictional-owner-identity";

fn verified_match() -> ConfiguredServiceMatch {
    configured_service_match(&format!("Bearer {FIXTURE_MATCH}"), FIXTURE_MATCH)
        .unwrap()
        .unwrap()
}

fn fixture(schema_and_rows: &str, query_only: bool) -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    // Deliberately omit uniqueness constraints to exercise fail-closed
    // validation even if a damaged legacy schema produces duplicates.
    connection
        .execute_batch(
            "CREATE TABLE settings(key TEXT,value TEXT);
             CREATE TABLE users(id TEXT,username TEXT,role TEXT);",
        )
        .unwrap();
    connection.execute_batch(schema_and_rows).unwrap();
    if query_only {
        connection.execute_batch("PRAGMA query_only=ON").unwrap();
    }
    ReadStore { connection }
}

const OWNER_ROW: &str = "INSERT INTO users VALUES('fictional-owner','fixture-display','owner');
     INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');";

#[test]
fn configured_identity_is_same_store_exact_and_read_only() {
    let store = fixture(OWNER_ROW, true);
    let second_same_values = fixture(OWNER_ROW, true);
    let observed = store.observe_configured_owner(verified_match()).unwrap();
    let facts = observed.current_identity(&store).unwrap();
    assert_eq!(facts.user_id(), "fictional-owner");
    assert_eq!(facts.username(), "fixture-display");
    assert_eq!(facts.role(), "owner");
    assert!(matches!(
        observed.current_identity(&second_same_values),
        Err(ConfiguredOwnerError::StoreMismatch)
    ));
    assert!(matches!(
        fixture(OWNER_ROW, false).observe_configured_owner(verified_match()),
        Err(ConfiguredOwnerError::ReadOnlyRequired)
    ));
    let total_changes: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |row| row.get(0))
        .unwrap();
    assert_eq!(total_changes, 2);
}

#[test]
fn configured_owner_missing_ambiguous_malformed_or_wrong_role_are_refused() {
    use ConfiguredOwnerError::*;
    for (sql, expected) in [
        ("", MissingConfiguredOwner),
        (
            "INSERT INTO settings VALUES('service_owner_user_id','fictional-missing');",
            MissingConfiguredOwner,
        ),
        (
            "INSERT INTO users VALUES('fictional-other','fixture-display','user');
             INSERT INTO settings VALUES('service_owner_user_id','fictional-other');",
            InvalidOwnerIdentity,
        ),
        (
            "INSERT INTO users VALUES('fictional-owner','  ','owner');
             INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');",
            InvalidOwnerIdentity,
        ),
        (
            "INSERT INTO users VALUES('fictional-owner',X'00','owner');
             INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');",
            InvalidOwnerIdentity,
        ),
        (
            "INSERT INTO users VALUES('fictional-owner','fixture-display','owner'),
                                      ('fictional-owner','fixture-other','owner');
             INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');",
            AmbiguousConfiguredOwner,
        ),
        (
            "INSERT INTO users VALUES('fictional-owner','fixture-display','owner');
             INSERT INTO settings VALUES('service_owner_user_id','fictional-owner'),
                                        ('service_owner_user_id','fictional-orphan');",
            AmbiguousConfiguredOwner,
        ),
    ] {
        let store = fixture(sql, true);
        let receipt = store.observe_configured_owner(verified_match());
        assert_eq!(receipt.err(), Some(expected));
    }
}

#[test]
fn later_consumer_rechecks_same_configured_identity() {
    let store = fixture(OWNER_ROW, true);
    let observed = store.observe_configured_owner(verified_match()).unwrap();
    // Only the isolated fixture is mutable. A changed row must not pass as
    // the earlier observation even though the same read-store is borrowed.
    store
        .connection
        .execute_batch(
            "PRAGMA query_only=OFF;
             UPDATE users SET username='fixture-new-display';
             PRAGMA query_only=ON;",
        )
        .unwrap();
    assert!(matches!(
        observed.current_identity(&store),
        Err(ConfiguredOwnerError::OwnerChanged)
    ));
}
