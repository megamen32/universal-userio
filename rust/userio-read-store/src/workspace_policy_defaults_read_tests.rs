use super::*;

fn fixture() -> ReadStore {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
      CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,PRIMARY KEY(user_id,key));
      INSERT INTO workspace_policy_defaults VALUES('a','direct',0),('a','group',1),('b','direct',1),('b','channel',1);
      INSERT INTO user_preferences VALUES('a','workspace_policy_revision','7'),('b','workspace_policy_revision','99'); PRAGMA query_only=ON;").unwrap();
    ReadStore { connection: db }
}
#[test]
fn exact_defaults_override_owner_revision_and_known_absent() {
    let store = fixture();
    for (owner, expected) in [
        (
            "a",
            json!({"defaults":{"direct":false,"group":true,"channel":false,"unknown":false,"telegram_bot":false},"revision":7}),
        ),
        (
            "b",
            json!({"defaults":{"direct":true,"group":false,"channel":true,"unknown":false,"telegram_bot":false},"revision":99}),
        ),
        (
            "missing",
            json!({"defaults":{"direct":true,"group":false,"channel":false,"unknown":false,"telegram_bot":false},"revision":0}),
        ),
    ] {
        let owner = AdmittedOwner::from_admission(owner).unwrap();
        assert_eq!(
            store
                .owner_workspace_policy_defaults(&owner, ReadCapabilityFact::Enabled)
                .unwrap(),
            expected
        );
    }
}
#[test]
fn read_disabled_or_unverified_refuses_before_schema_and_corruption_does_not_leak() {
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let empty = ReadStore {
        connection: rusqlite::Connection::open_in_memory().unwrap(),
    };
    assert!(matches!(
        empty.owner_workspace_policy_defaults(&owner, ReadCapabilityFact::Disabled),
        Err(WorkspacePolicyReadError::Projection(
            crate::workspace_chat_policy::WorkspaceProjectionError::ReadCapabilityDisabled
        ))
    ));
    assert!(matches!(
        empty.owner_workspace_policy_defaults(&owner, ReadCapabilityFact::Unverified),
        Err(WorkspacePolicyReadError::Projection(
            crate::workspace_chat_policy::WorkspaceProjectionError::ReadCapabilityUnverified
        ))
    ));
    let store = fixture();
    store.connection.execute_batch("PRAGMA query_only=OFF; INSERT INTO workspace_policy_defaults VALUES('a','unexpected',1); PRAGMA query_only=ON;").unwrap();
    assert!(matches!(
        store.owner_workspace_policy_defaults(&owner, ReadCapabilityFact::Enabled),
        Err(WorkspacePolicyReadError::InvalidStoredFacts)
    ));
    let other = AdmittedOwner::from_admission("b").unwrap();
    assert_eq!(
        store
            .owner_workspace_policy_defaults(&other, ReadCapabilityFact::Enabled)
            .unwrap()["revision"],
        99
    );
    store.connection.execute_batch("PRAGMA query_only=OFF; DELETE FROM workspace_policy_defaults WHERE user_id='a' AND conversation_kind='unexpected'; UPDATE user_preferences SET value='invalid' WHERE user_id='a'; PRAGMA query_only=ON;").unwrap();
    assert!(matches!(
        store.owner_workspace_policy_defaults(&owner, ReadCapabilityFact::Enabled),
        Err(WorkspacePolicyReadError::InvalidStoredFacts)
    ));
}
