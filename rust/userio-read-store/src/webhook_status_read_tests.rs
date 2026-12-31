use super::*;

fn fixture() -> ReadStore {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE user_webhook_settings(user_id TEXT PRIMARY KEY,enabled INTEGER,endpoint TEXT,secret_ref TEXT,include_message_text INTEGER,last_attempt_at REAL,last_success_at REAL,last_error TEXT);
    INSERT INTO user_webhook_settings VALUES('a',1,'https://fictional.invalid/path','fictional-presence-only',0,10.5,9.25,'fictional error'),('b',0,'','',1,NULL,NULL,''); PRAGMA query_only=ON;").unwrap();
    ReadStore { connection: db }
}
#[test]
fn exact_status_missing_and_separate_owners_only() {
    let store = fixture();
    for (id, expected) in [
        (
            "a",
            json!({"configured":true,"enabled":true,"endpoint":"https://fictional.invalid/path","include_message_text":false,"secret_configured":true,"last_attempt_at":10.5,"last_success_at":9.25,"last_error":"fictional error"}),
        ),
        (
            "b",
            json!({"configured":true,"enabled":false,"endpoint":"","include_message_text":true,"secret_configured":false,"last_attempt_at":null,"last_success_at":null,"last_error":""}),
        ),
        (
            "missing",
            json!({"configured":false,"enabled":false,"endpoint":"","include_message_text":false,"secret_configured":false,"last_attempt_at":null,"last_success_at":null,"last_error":""}),
        ),
    ] {
        let owner = AdmittedOwner::from_admission(id).unwrap();
        assert_eq!(
            store
                .owner_incoming_webhook_status(&owner, ReadCapabilityFact::Enabled)
                .unwrap(),
            expected
        );
    }
}
#[test]
fn gate_before_schema_and_nonfinite_or_duplicate_owner_refused() {
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let empty = ReadStore {
        connection: rusqlite::Connection::open_in_memory().unwrap(),
    };
    use crate::workspace_chat_policy::WorkspaceProjectionError;
    for (read, expected) in [
        (
            ReadCapabilityFact::Disabled,
            WorkspaceProjectionError::ReadCapabilityDisabled,
        ),
        (
            ReadCapabilityFact::Unverified,
            WorkspaceProjectionError::ReadCapabilityUnverified,
        ),
    ] {
        assert!(
            matches!(empty.owner_incoming_webhook_status(&owner,read),Err(WorkspacePolicyReadError::Projection(error)) if error==expected)
        );
    }
    let store = fixture();
    store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE user_webhook_settings SET last_attempt_at=1e999 WHERE user_id='a'; PRAGMA query_only=ON;").unwrap();
    assert!(matches!(
        store.owner_incoming_webhook_status(&owner, ReadCapabilityFact::Enabled),
        Err(WorkspacePolicyReadError::InvalidStoredFacts)
    ));
    let b = AdmittedOwner::from_admission("b").unwrap();
    assert_eq!(
        store
            .owner_incoming_webhook_status(&b, ReadCapabilityFact::Enabled)
            .unwrap()["configured"],
        true
    );
    let duplicate = ReadStore {
        connection: rusqlite::Connection::open_in_memory().unwrap(),
    };
    duplicate.connection.execute_batch("CREATE TABLE user_webhook_settings(user_id TEXT,enabled INTEGER,endpoint TEXT,secret_ref TEXT,include_message_text INTEGER,last_attempt_at REAL,last_success_at REAL,last_error TEXT); INSERT INTO user_webhook_settings VALUES('a',0,'','',0,NULL,NULL,''),('a',0,'','',0,NULL,NULL,''); PRAGMA query_only=ON;").unwrap();
    assert!(matches!(
        duplicate.owner_incoming_webhook_status(&owner, ReadCapabilityFact::Enabled),
        Err(WorkspacePolicyReadError::InvalidStoredFacts)
    ));
}
