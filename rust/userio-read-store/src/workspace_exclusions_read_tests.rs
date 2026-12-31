use super::*;
use rusqlite::Connection;
fn fixture() -> ReadStore {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/workspace_exclusions_read.sql"
    ))
    .unwrap();
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    ReadStore { connection: db }
}
#[test]
fn same_owner_order_orphan_and_foreign_chat_refusal() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let result = store
        .workspace_exclusions_list(&owner, ReadCapabilityFact::Enabled)
        .unwrap();
    assert_eq!(
        result,
        json!({"ok":true,"exclusions":[
          {"conversation_id":"orphan","source":"sms","chat_name":null,"reason":"toy orphan","created_at":2.5,"updated_at":9.0},
          {"conversation_id":"c1","source":"sms","chat_name":"Toy chat one","reason":"","created_at":1.5,"updated_at":8.0},
          {"conversation_id":"c2","source":"telegram","chat_name":"Toy chat two","reason":"toy reason","created_at":1.25,"updated_at":8.0}
        ]})
    );
    let absent = AdmittedOwner::from_admission("absent").unwrap();
    assert_eq!(
        store
            .workspace_exclusions_list(&absent, ReadCapabilityFact::Enabled)
            .unwrap(),
        json!({"ok":true,"exclusions":[]})
    );
}
#[test]
fn unavailable_or_disabled_read_refuses_before_catalogue() {
    let db = Connection::open_in_memory().unwrap();
    let store = ReadStore { connection: db };
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    for read in [ReadCapabilityFact::Disabled, ReadCapabilityFact::Unverified] {
        assert!(matches!(
            store.workspace_exclusions_list(&owner, read),
            Err(WorkspacePolicyReadError::Projection(_))
        ));
    }
    assert!(matches!(
        store.workspace_exclusions_list(&owner, ReadCapabilityFact::Enabled),
        Err(WorkspacePolicyReadError::Storage(_))
    ));
}
