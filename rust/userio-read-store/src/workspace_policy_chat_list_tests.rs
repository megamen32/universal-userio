use super::*;
use rusqlite::Connection;
fn fixture() -> ReadStore {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/workspace_chat_policy.sql"))
        .unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/workspace_policy_chat_list.sql"
    ))
    .unwrap();
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    ReadStore { connection: db }
}
#[test]
fn same_owner_order_reason_denies_revision_and_filters() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let list = store
        .workspace_policy_chats_list(
            &owner,
            ReadCapabilityFact::Enabled,
            ChatListFilters::default(),
        )
        .unwrap();
    assert_eq!(list["revision"], 7);
    let rows = list["chats"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| r["conversation_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["c2", "c3", "c1", "c4"]
    );
    assert_eq!(
        rows.iter()
            .map(|r| r["allowed"].as_bool().unwrap())
            .collect::<Vec<_>>(),
        [true, false, false, false]
    );
    assert_eq!(rows[1]["reason"], "");
    assert_eq!(rows[1]["action"], "ignore");
    assert_eq!(rows[1]["account_ai_disabled"], true);
    assert!(rows.iter().all(|r| r.get("policy_revision").is_none()));
    let filtered = store
        .workspace_policy_chats_list(
            &owner,
            ReadCapabilityFact::Enabled,
            ChatListFilters {
                source: "sms",
                action: "ignore",
                query: "Toy alpha",
                limit: 1,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(filtered["chats"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["chats"][0]["conversation_id"], "c3");
    let empty = store
        .workspace_policy_chats_list(
            &owner,
            ReadCapabilityFact::Enabled,
            ChatListFilters {
                offset: 100,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(empty, json!({"ok":true,"chats":[],"revision":7}));
}
#[test]
fn denied_read_and_invalid_filters_refuse() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    for read in [ReadCapabilityFact::Disabled, ReadCapabilityFact::Unverified] {
        assert!(matches!(
            store.workspace_policy_chats_list(&owner, read, ChatListFilters::default()),
            Err(ChatListError::Read(_))
        ));
    }
    assert!(matches!(
        store.workspace_policy_chats_list(
            &owner,
            ReadCapabilityFact::Enabled,
            ChatListFilters {
                limit: 201,
                ..Default::default()
            }
        ),
        Err(ChatListError::InvalidLimit)
    ));
    assert!(matches!(
        store.workspace_policy_chats_list(
            &owner,
            ReadCapabilityFact::Enabled,
            ChatListFilters {
                offset: -1,
                ..Default::default()
            }
        ),
        Err(ChatListError::InvalidOffset)
    ));
    assert!(matches!(
        store.workspace_policy_chats_list(
            &owner,
            ReadCapabilityFact::Enabled,
            ChatListFilters {
                action: "x",
                ..Default::default()
            }
        ),
        Err(ChatListError::UnsupportedAction)
    ));
}
