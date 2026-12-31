use super::*;

fn fixture() -> ReadStore {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/workspace_chat_policy.sql"))
        .unwrap();
    db.execute_batch("
      INSERT INTO conversations VALUES('a','fixture-chat','telegram','account','peer','Toy','direct',12),('b','fixture-chat','telegram','account','other-peer','Other','direct',99),('b','foreign-only','telegram','account','other-peer','Other','direct',99);
      INSERT INTO phone_conversation_aliases VALUES('a','old','fixture-chat');
      INSERT INTO workspace_chat_rules VALUES('b','fixture-chat','ignore','foreign'); PRAGMA query_only=ON;").unwrap();
    ReadStore { connection: db }
}
#[test]
fn actual_existing_query_trim_alias_owner_and_wrapper() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let direct = store
        .workspace_policy_for_conversation_id(&owner, "fixture-chat", ReadCapabilityFact::Enabled)
        .unwrap();
    let wrapped = store
        .owner_workspace_policy_evaluate_mcp(
            &owner,
            ReadCapabilityFact::Enabled,
            &json!({"conversation_id":"  old\u{1c} "}),
        )
        .unwrap();
    assert_eq!(wrapped, json!({"ok":true,"chat":direct}));
    assert_eq!(wrapped["chat"]["chat_name"], "Toy");
    assert_eq!(wrapped["chat"]["allowed"], true);
}
#[test]
fn required_missing_refusal_and_unverified_before_db() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    for args in [
        json!({}),
        json!({"conversation_id":" "}),
        json!({"conversation_id":null}),
    ] {
        assert_eq!(
            store
                .owner_workspace_policy_evaluate_mcp(&owner, ReadCapabilityFact::Enabled, &args)
                .unwrap(),
            json!({"ok":false,"error":"field conversation_id: expected a required value"})
        );
    }
    assert_eq!(
        store
            .owner_workspace_policy_evaluate_mcp(
                &owner,
                ReadCapabilityFact::Enabled,
                &json!({"conversation_id":"foreign-only"})
            )
            .unwrap(),
        json!({"ok":false,"error":"conversation not found"})
    );
    let empty = ReadStore {
        connection: rusqlite::Connection::open_in_memory().unwrap(),
    };
    assert_eq!(
        empty
            .owner_workspace_policy_evaluate_mcp(
                &owner,
                ReadCapabilityFact::Disabled,
                &json!({"conversation_id":"fixture-chat"})
            )
            .unwrap(),
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    assert!(matches!(
        empty.owner_workspace_policy_evaluate_mcp(
            &owner,
            ReadCapabilityFact::Unverified,
            &json!({"conversation_id":"fixture-chat"})
        ),
        Err(WorkspacePolicyReadError::Projection(
            WorkspaceProjectionError::ReadCapabilityUnverified
        ))
    ));
    assert!(empty
        .owner_workspace_policy_evaluate_mcp(
            &owner,
            ReadCapabilityFact::Enabled,
            &json!({"conversation_id":"fixture-chat","owner":"b"})
        )
        .is_err());
}
