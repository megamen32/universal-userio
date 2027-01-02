use super::*;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!(
            "../tests/fixtures/owner_messages_after_metadata.sql"
        ))
        .unwrap();
    ReadStore { connection }
}
fn rows(store: &ReadStore, owner: &str, chat: &str, anchor: &str) -> Vec<String> {
    let owner = AdmittedOwner::from_admission(owner).unwrap();
    store
        .owner_messages_after_metadata(&owner, chat, anchor)
        .unwrap()
        .into_iter()
        .map(|r| r.message_id)
        .collect()
}
#[test]
fn deleted_anchor_and_latest_five_reverse_with_time_rowid_tie() {
    let store = fixture();
    assert_eq!(
        rows(&store, "fictional-a", "canonical", "anchor"),
        vec!["out-13", "out-14", "out-15", "out-16", "out-17"]
    );
    assert_eq!(
        rows(&store, "fictional-a", "old", "anchor"),
        vec!["out-13", "out-14", "out-15", "out-16", "out-17"]
    );
    assert_eq!(
        rows(&store, "fictional-a", "canonical", "rowid: +١_٠ "),
        vec!["out-13", "out-14", "out-15", "out-16", "out-17"]
    );
    assert_eq!(
        rows(&store, "fictional-a", "canonical", "rowid: 11 "),
        vec!["out-13", "out-14", "out-15", "out-16", "out-17"]
    );
}
#[test]
fn ambiguous_missing_invalid_anchor_and_foreign_scope_empty() {
    let store = fixture();
    for anchor in ["ambiguous", "missing", "rowid:invalid", "rowid:999"] {
        assert!(rows(&store, "fictional-a", "canonical", anchor).is_empty());
    }
    assert!(rows(&store, "fictional-a", "foreign-alias", "anchor").is_empty());
    assert_eq!(
        rows(&store, "fictional-a", "chain", "old-anchor"),
        vec!["old-out"]
    );
    assert_eq!(
        rows(&store, "fictional-b", "canonical", "anchor"),
        vec!["foreign-out"]
    );
}
#[test]
fn strict_boundary_and_unsupported_or_storage_errors_distinct() {
    let store = fixture();
    assert_eq!(
        rows(&store, "fictional-a", "canonical", "rowid:16"),
        vec!["out-17"]
    );
    let owner = AdmittedOwner::from_admission("fictional-a").unwrap();
    assert!(matches!(
        store.owner_messages_after_metadata(&owner, "canonical", "rowid:9223372036854775808"),
        Err(OwnerMessagesAfterError::Anchor(
            AnchorMetadataError::RowidOutOfRange
        ))
    ));
    let empty = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    assert!(matches!(
        empty.owner_messages_after_metadata(&owner, "canonical", "anchor"),
        Err(OwnerMessagesAfterError::Storage(_))
    ));
}
