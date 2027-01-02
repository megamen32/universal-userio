use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::ConfiguredOwnerError,
};
use rusqlite::Connection;

fn fixture(rows: &str) -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE users(id TEXT, username TEXT, role TEXT, created_at REAL);
        CREATE TABLE settings(key TEXT, value TEXT);",
        )
        .unwrap();
    connection.execute_batch(rows).unwrap();
    connection.execute_batch("PRAGMA query_only=ON").unwrap();
    ReadStore { connection }
}

fn verified(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    let token = "fictional-bootstrap-fixture";
    let receipt = configured_service_match(&format!("Bearer {token}"), token)
        .unwrap()
        .unwrap();
    store.observe_configured_owner(receipt).unwrap()
}

const MATCHED: &str = "INSERT INTO users VALUES('fictional-owner','fixture-display','owner',1);
    INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');";

#[test]
fn exact_existing_earliest_match_remains_read_only_and_noncommittable() {
    let store = fixture(&format!(
        "{MATCHED} INSERT INTO users VALUES
        ('later-owner','later-display','owner',2),
        ('earlier-user','earlier-display','user',0);"
    ));
    let same_values_other_store = fixture(MATCHED);
    let receipt = verified(&store);
    let changes: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    let observed = receipt.observe_earliest_bootstrap(&store).unwrap();
    assert_eq!(observed.configured_facts().user_id(), "fictional-owner");
    assert_eq!(observed.blocked(), BootstrapBlocker::MissingWritableCustody);
    assert!(matches!(
        receipt.observe_earliest_bootstrap(&same_values_other_store),
        Err(BootstrapObservationError::RetainedOwner(
            ConfiguredOwnerError::StoreMismatch
        ))
    ));
    assert_eq!(
        store
            .connection
            .query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        changes
    );
}

#[test]
fn earlier_or_tied_different_owner_is_not_reinterpreted() {
    for (time, error) in [
        (0, BootstrapObservationError::NotEarliestConfiguredOwner),
        (1, BootstrapObservationError::AmbiguousEarliestOwner),
    ] {
        let store = fixture(&format!("{MATCHED} INSERT INTO users VALUES('other-fixture-owner','different-display','owner',{time});"));
        assert_eq!(
            verified(&store).observe_earliest_bootstrap(&store).err(),
            Some(error)
        );
    }
}

#[test]
fn malformed_time_and_changed_retained_identity_refuse() {
    let malformed = fixture(
        "INSERT INTO users VALUES('fictional-owner','fixture-display','owner','bad');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');",
    );
    assert_eq!(
        verified(&malformed)
            .observe_earliest_bootstrap(&malformed)
            .err(),
        Some(BootstrapObservationError::InvalidOwnerMetadata)
    );
    let store = fixture(MATCHED);
    let receipt = verified(&store);
    store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE users SET username='changed-display'; PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        receipt.observe_earliest_bootstrap(&store).err(),
        Some(BootstrapObservationError::RetainedOwner(
            ConfiguredOwnerError::OwnerChanged
        ))
    );
}

#[test]
fn missing_retained_setting_and_readonly_guard_are_not_bypassed() {
    let store = fixture(MATCHED);
    let receipt = verified(&store);
    store
        .connection
        .execute_batch("PRAGMA query_only=OFF")
        .unwrap();
    assert_eq!(
        receipt.observe_earliest_bootstrap(&store).err(),
        Some(BootstrapObservationError::RetainedOwner(
            ConfiguredOwnerError::ReadOnlyRequired
        ))
    );
    store
        .connection
        .execute_batch("DELETE FROM settings; PRAGMA query_only=ON;")
        .unwrap();
    assert_eq!(
        receipt.observe_earliest_bootstrap(&store).err(),
        Some(BootstrapObservationError::RetainedOwner(
            ConfiguredOwnerError::MissingConfiguredOwner
        ))
    );
}
