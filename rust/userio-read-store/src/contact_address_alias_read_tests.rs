use super::*;
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!(
            "../tests/fixtures/contact_address_alias_read.sql"
        ))
        .unwrap();
    ReadStore { connection }
}

#[test]
fn exact_owner_and_address_and_one_hop_alias() {
    let store = fixture();
    let a = AdmittedOwner::from_admission("fictional-owner-a").unwrap();
    let b = AdmittedOwner::from_admission("fictional-owner-b").unwrap();
    let address = "fictional-contact-marker";
    assert_eq!(
        store
            .conversation_id_for_normalized_contact_address(&a, address)
            .unwrap()
            .as_deref(),
        Some("canonical")
    );
    assert_eq!(
        store
            .conversation_id_for_normalized_contact_address(&b, address)
            .unwrap()
            .as_deref(),
        Some("foreign-canonical")
    );
    assert_eq!(
        store
            .conversation_id_for_normalized_contact_address(&a, "other-marker")
            .unwrap()
            .as_deref(),
        Some("plain")
    );
    assert_eq!(
        store
            .conversation_id_for_normalized_contact_address(&b, "other-marker")
            .unwrap(),
        None
    );
}

#[test]
fn metadata_does_not_infer_account_or_require_target_row() {
    let store = fixture();
    let a = AdmittedOwner::from_admission("fictional-owner-a").unwrap();
    assert_eq!(
        store
            .conversation_id_for_normalized_contact_address(&a, "dangling-marker")
            .unwrap()
            .as_deref(),
        Some("missing-target")
    );
    // A foreign alias on the exact same old ID is not a same-owner hop.
    assert_eq!(
        store
            .conversation_id_for_normalized_contact_address(&a, "other-marker")
            .unwrap()
            .as_deref(),
        Some("plain")
    );
}

#[test]
fn empty_and_missing_normalized_key_and_sql_error() {
    let store = fixture();
    let a = AdmittedOwner::from_admission("fictional-owner-a").unwrap();
    assert_eq!(
        store
            .conversation_id_for_normalized_contact_address(&a, "")
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .conversation_id_for_normalized_contact_address(&a, "missing-marker")
            .unwrap(),
        None
    );
    let no_schema = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    assert_eq!(
        no_schema
            .conversation_id_for_normalized_contact_address(&a, "")
            .unwrap(),
        None
    );
    assert!(no_schema
        .conversation_id_for_normalized_contact_address(&a, "fictional-contact-marker")
        .is_err());
}
