use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::VerifiedConfiguredOwner,
    secretary_schema_migration::workspace_secretary_base_schema::stage_workspace_events_base_schema,
    ReadStore,
};
use rusqlite::Connection;

#[test]
fn metadata_only_added_once_and_current_base_compatible_then_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_workspace_events_base_schema(&mut tx).unwrap();
    tx.execute("INSERT INTO workspace_events(user_id,source,message_id,conversation_id) VALUES('fixture-owner','fixture','m1','c1')",[]).unwrap();
    let staged = stage_workspace_queued_at_metadata(&tx).unwrap();
    assert!(staged.added());
    assert_eq!(
        tx.query_row("SELECT queued_at FROM workspace_events", [], |r| r
            .get::<_, f64>(0))
            .unwrap(),
        0.0
    );
    // Exact later append is now recognized by original base validator on restart.
    stage_workspace_events_base_schema(&mut tx).unwrap();
    assert!(!stage_workspace_queued_at_metadata(&tx).unwrap().added());
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM sqlite_schema WHERE name='workspace_events'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn malformed_existing_column_is_refused_without_rewrite() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_workspace_events_base_schema(&mut tx).unwrap();
    tx.execute_batch("ALTER TABLE workspace_events ADD COLUMN queued_at REAL NOT NULL DEFAULT 1")
        .unwrap();
    assert_eq!(
        stage_workspace_queued_at_metadata(&tx).err(),
        Some(AdditiveFlagsError::IncompatibleSchema)
    );
    tx.rollback().unwrap();
}

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT,created_at REAL);
        CREATE TABLE settings(key TEXT,value TEXT);
        INSERT INTO users VALUES('fixture-owner','fixture-display','owner',1);
        INSERT INTO settings VALUES('service_owner_user_id','fixture-owner'); PRAGMA query_only=ON;").unwrap();
    ReadStore { connection }
}
fn verified(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    let token = "fictional-queue-time";
    let receipt = configured_service_match(&format!("Bearer {token}"), token)
        .unwrap()
        .unwrap();
    store.observe_configured_owner(receipt).unwrap()
}

#[test]
fn sample_only_on_added_and_read_owner_never_global_writer() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_workspace_events_base_schema(&mut tx).unwrap();
    let added = stage_workspace_queued_at_metadata(&tx).unwrap();
    let proposed = propose_global_queued_at_backfill(&observed, &added, Some(42.5))
        .unwrap()
        .unwrap();
    assert_eq!(proposed.observed_owner_id, "fixture-owner");
    assert_eq!(proposed.sampled_at, 42.5);
    assert_eq!(
        proposed.blocked,
        [
            QueueTimeBlocker::MissingGlobalWriterCustody,
            QueueTimeBlocker::MissingAllOwnerQueueSnapshot,
            QueueTimeBlocker::MissingSameTransactionProof
        ]
    );
    assert_eq!(
        propose_global_queued_at_backfill(&observed, &added, None).err(),
        Some(QueueTimeProposalError::MissingTimestamp)
    );
    assert_eq!(
        propose_global_queued_at_backfill(&observed, &added, Some(f64::NAN)).err(),
        Some(QueueTimeProposalError::NonfiniteTimestamp)
    );
    let present = stage_workspace_queued_at_metadata(&tx).unwrap();
    assert!(propose_global_queued_at_backfill(&observed, &present, None)
        .unwrap()
        .is_none());
    assert_eq!(
        propose_global_queued_at_backfill(&observed, &present, Some(42.5)).err(),
        Some(QueueTimeProposalError::UnexpectedTimestamp)
    );
    assert_eq!(
        BACKFILL_TEMPLATE,
        "UPDATE main.workspace_events SET queued_at=?1"
    );
    tx.rollback().unwrap();
}
