use super::*;
use rusqlite::Connection;
fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!(
            "../tests/fixtures/latest_incoming_message_metadata.sql"
        ))
        .unwrap();
    ReadStore { connection }
}
fn latest(store: &ReadStore, owner: &str, chat: &str) -> Option<LatestIncomingMetadata> {
    let owner = AdmittedOwner::from_admission(owner).unwrap();
    store
        .latest_incoming_message_metadata(&owner, chat)
        .unwrap()
}
fn expected(source: &str, id: &str) -> Option<LatestIncomingMetadata> {
    Some(LatestIncomingMetadata {
        source: source.into(),
        message_id: id.into(),
    })
}
#[test]
fn latest_incoming_nondeleted_received_and_rowid_tie() {
    let store = fixture();
    assert_eq!(
        latest(&store, "fictional-a", "canonical"),
        expected("other", "latest-tie")
    );
    assert_eq!(
        latest(&store, "fictional-a", "old"),
        expected("other", "latest-tie")
    );
    assert_eq!(
        latest(&store, "fictional-a", "chain"),
        expected("local", "old-only")
    );
}
#[test]
fn foreign_owner_and_alias_never_cross_and_missing_is_none() {
    let store = fixture();
    assert_eq!(
        latest(&store, "fictional-b", "canonical"),
        expected("local", "foreign-latest")
    );
    assert_eq!(latest(&store, "fictional-a", "foreign-alias"), None);
    assert_eq!(latest(&store, "fictional-a", "only-outgoing"), None);
    assert_eq!(latest(&store, "fictional-a", "missing"), None);
    assert_eq!(latest(&store, "fictional-missing", "canonical"), None);
}
#[test]
fn missing_schema_is_storage_failure_not_absence() {
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let owner = AdmittedOwner::from_admission("fictional-a").unwrap();
    assert!(store
        .latest_incoming_message_metadata(&owner, "canonical")
        .is_err());
}
