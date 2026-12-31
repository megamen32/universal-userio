use super::*;
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!(
            "../tests/fixtures/inbound_message_key_occupancy.sql"
        ))
        .unwrap();
    ReadStore { connection }
}
fn key<'a>(source: &'a str, id: &'a str, conversation: &'a str) -> InboundMessageKey<'a> {
    InboundMessageKey {
        source,
        message_id: id,
        selected_conversation: conversation,
    }
}
#[test]
fn same_owner_source_key_exact_conversation_or_conflict() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fictional-owner-a").unwrap();
    assert_eq!(
        store
            .observe_inbound_message_key(&owner, key("local", "same-key", "first"))
            .unwrap(),
        MessageKeyOccupancy::SameConversationReplay
    );
    assert_eq!(
        store
            .observe_inbound_message_key(&owner, key("local", "same-key", "unrelated"))
            .unwrap(),
        MessageKeyOccupancy::ConflictingConversation
    );
    assert_eq!(
        store
            .observe_inbound_message_key(&owner, key("other", "same-key", "second"))
            .unwrap(),
        MessageKeyOccupancy::SameConversationReplay
    );
    assert_eq!(
        store
            .observe_inbound_message_key(&owner, key("LOCAL", "same-key", "first"))
            .unwrap(),
        MessageKeyOccupancy::AbsentNeedsInsertCandidate
    );
}
#[test]
fn foreign_owner_key_never_inferred_and_missing_is_not_insert_success() {
    let store = fixture();
    let a = AdmittedOwner::from_admission("fictional-owner-a").unwrap();
    let b = AdmittedOwner::from_admission("fictional-owner-b").unwrap();
    assert_eq!(
        store
            .observe_inbound_message_key(&a, key("local", "foreign-only", "third"))
            .unwrap(),
        MessageKeyOccupancy::AbsentNeedsInsertCandidate
    );
    assert_eq!(
        store
            .observe_inbound_message_key(&b, key("local", "foreign-only", "third"))
            .unwrap(),
        MessageKeyOccupancy::SameConversationReplay
    );
    assert_eq!(
        store
            .observe_inbound_message_key(&a, key("local", "missing", "first"))
            .unwrap(),
        MessageKeyOccupancy::AbsentNeedsInsertCandidate
    );
}
#[test]
fn malformed_selection_and_bad_schema_refuse() {
    let store = fixture();
    let a = AdmittedOwner::from_admission("fictional-owner-a").unwrap();
    for k in [
        key("", "same-key", "first"),
        key("local", "", "first"),
        key("local", "same-key", ""),
    ] {
        assert!(matches!(
            store.observe_inbound_message_key(&a, k),
            Err(MessageKeyOccupancyError::InvalidSelection)
        ));
    }
    let empty = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    assert!(matches!(
        empty.observe_inbound_message_key(&a, key("local", "same-key", "first")),
        Err(MessageKeyOccupancyError::Storage(_))
    ));
    assert!(matches!(
        store.observe_inbound_message_key(&a, key("local", "empty-conversation", "first")),
        Err(MessageKeyOccupancyError::IncoherentStoredMetadata)
    ));
    let duplicate = Connection::open_in_memory().unwrap();
    duplicate.execute_batch("CREATE TABLE messages(user_id,source,message_id,conversation_id); INSERT INTO messages VALUES ('fictional-owner-a','local','same-key','first'),('fictional-owner-a','local','same-key','first')").unwrap();
    assert!(matches!(
        ReadStore {
            connection: duplicate
        }
        .observe_inbound_message_key(&a, key("local", "same-key", "first")),
        Err(MessageKeyOccupancyError::IncoherentStoredMetadata)
    ));
}
