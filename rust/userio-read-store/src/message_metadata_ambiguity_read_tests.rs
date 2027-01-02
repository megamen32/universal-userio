use super::*;
use rusqlite::Connection;
fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!(
            "../tests/fixtures/message_metadata_ambiguity_read.sql"
        ))
        .unwrap();
    ReadStore { connection }
}
fn owner() -> AdmittedOwner<'static> {
    AdmittedOwner::from_admission("fictional-a").unwrap()
}
fn expected(source: &str, id: &str, chat: &str) -> Option<SelectedMessageMetadata> {
    Some(SelectedMessageMetadata {
        source: source.into(),
        message_id: id.into(),
        conversation_id: chat.into(),
    })
}
#[test]
fn legacy_broad_and_exact_source_ambiguity_before_chat_consistency() {
    let store = fixture();
    for source in [None, Some("")] {
        assert!(matches!(
            store.select_message_metadata(&owner(), "same", source, None),
            Err(MessageMetadataReadError::Ambiguous)
        ));
        assert!(matches!(
            store.select_message_metadata(&owner(), "same", source, Some("local-chat")),
            Err(MessageMetadataReadError::Ambiguous)
        ));
    }
    assert_eq!(
        store
            .select_message_metadata(&owner(), "same", Some("local"), Some("local-chat"))
            .unwrap(),
        expected("local", "same", "local-chat")
    );
    assert!(matches!(
        store.select_message_metadata(&owner(), "same", Some("local"), Some("other-chat")),
        Err(MessageMetadataReadError::ConversationMismatch)
    ));
    assert_eq!(
        store
            .select_message_metadata(&owner(), "same", Some("LOCAL"), None)
            .unwrap(),
        None
    );
}
#[test]
fn exact_mail_family_and_deleted_rows_and_foreign_owner() {
    let store = fixture();
    for source in ["mail", "email", "gmail"] {
        assert!(matches!(
            store.select_message_metadata(&owner(), "mail-key", Some(source), None),
            Err(MessageMetadataReadError::Ambiguous)
        ));
        assert_eq!(
            store
                .select_message_metadata(&owner(), "unique-mail", Some(source), None)
                .unwrap(),
            expected("gmail:fictional", "unique-mail", "gmail-chat")
        );
    }
    assert_eq!(
        store
            .select_message_metadata(&owner(), "mail-key", Some("gmail:fictional"), None)
            .unwrap(),
        expected("gmail:fictional", "mail-key", "gmail-chat")
    );
    assert_eq!(
        store
            .select_message_metadata(&owner(), "foreign-only", None, None)
            .unwrap(),
        None
    );
    let b = AdmittedOwner::from_admission("fictional-b").unwrap();
    assert_eq!(
        store
            .select_message_metadata(&b, "same", None, None)
            .unwrap(),
        expected("local", "same", "foreign-chat")
    );
}
#[test]
fn missing_and_storage_error_not_ambiguous_success() {
    let store = fixture();
    assert_eq!(
        store
            .select_message_metadata(&owner(), "missing", None, None)
            .unwrap(),
        None
    );
    let empty = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    assert!(matches!(
        empty.select_message_metadata(&owner(), "missing", None, None),
        Err(MessageMetadataReadError::Storage(_))
    ));
}
