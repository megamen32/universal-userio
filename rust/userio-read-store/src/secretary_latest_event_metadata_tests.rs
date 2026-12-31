use super::*;

fn fixture() -> ReadStore {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
      CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
      CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,received_at REAL,direction TEXT,deleted_at REAL,PRIMARY KEY(user_id,source,message_id));
      CREATE TABLE workspace_events(user_id TEXT,seq INTEGER,source TEXT,message_id TEXT,conversation_id TEXT,PRIMARY KEY(user_id,seq));
      INSERT INTO conversations VALUES('a','chat','local','','','direct'),('a','old','local','','','unknown'),('b','chat','local','','','direct');
      INSERT INTO phone_conversation_aliases VALUES('a','old','chat'),('a','chain','old'),('b','foreign','chat');
      INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,received_at,direction,deleted_at) VALUES
        (1,'a','local','first','chat',10,'incoming',NULL),
        (2,'a','local','tie','chat',10,'incoming',NULL),
        (3,'a','local','out','chat',20,'outgoing',NULL),
        (4,'a','local','deleted','chat',30,'incoming',1),
        (5,'b','local','first','chat',99,'incoming',NULL),
        (6,'a','other','first','old',50,'incoming',NULL);
      INSERT INTO workspace_events VALUES('a',1,'local','first','chat'),('a',2,'local','tie','chat'),('a',3,'local','out','chat'),('a',4,'local','deleted','chat'),('b',1,'local','first','chat'); PRAGMA query_only=ON;").unwrap();
    ReadStore { connection: db }
}
#[test]
fn latest_incoming_ties_alias_and_owner() {
    let store = fixture();
    let a = AdmittedOwner::from_admission("a").unwrap();
    let b = AdmittedOwner::from_admission("b").unwrap();
    let value = store
        .secretary_latest_event_metadata(&a, ReadCapabilityFact::Enabled, "old")
        .unwrap();
    assert_eq!(value.id, "chat");
    assert_eq!(value.event.unwrap().event_seq, 2);
    assert!(store
        .secretary_latest_event_metadata(&a, ReadCapabilityFact::Enabled, "chain")
        .unwrap()
        .event
        .is_none());
    assert_eq!(
        store
            .secretary_latest_event_metadata(&b, ReadCapabilityFact::Enabled, "chat")
            .unwrap()
            .event
            .unwrap()
            .received_at,
        99.0
    );
    assert!(matches!(
        store.secretary_latest_event_metadata(&a, ReadCapabilityFact::Enabled, "foreign"),
        Err(SecretaryEventMetadataError::ConversationNotFound)
    ));
}
#[test]
fn denied_without_schema_and_inconsistent_winner_refused() {
    let a = AdmittedOwner::from_admission("a").unwrap();
    let empty = ReadStore {
        connection: rusqlite::Connection::open_in_memory().unwrap(),
    };
    assert!(matches!(
        empty.secretary_latest_event_metadata(&a, ReadCapabilityFact::Disabled, "chat"),
        Err(SecretaryEventMetadataError::ReadCapabilityDisabled)
    ));
    assert!(matches!(
        empty.secretary_latest_event_metadata(&a, ReadCapabilityFact::Unverified, "chat"),
        Err(SecretaryEventMetadataError::AdmissionUnavailable)
    ));
    let store = fixture();
    store.connection.execute_batch("PRAGMA query_only=OFF; INSERT INTO workspace_events VALUES('a',5,'other','first','chat'); PRAGMA query_only=ON;").unwrap();
    assert!(matches!(
        store.secretary_latest_event_metadata(&a, ReadCapabilityFact::Enabled, "chat"),
        Err(SecretaryEventMetadataError::IncoherentStoredFacts)
    ));
}
