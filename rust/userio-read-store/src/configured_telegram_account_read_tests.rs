use super::*;
use crate::configured_auth_match::configured_service_match;
use rusqlite::Connection;
use serde_json::Value;

const OWNER: &str = "fictional-owner";
const ACCOUNT: &str = "fictional-telegram-account";

fn row(provider: &str, enabled: bool, read: bool) -> PublicAccountRow {
    PublicAccountRow {
        id: ACCOUNT.into(),
        provider: provider.into(),
        display_name: "fictional".into(),
        enabled,
        can_read: read,
        can_reply: false,
    }
}
fn fixture(row: &PublicAccountRow, user_read: bool) -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    // Deliberately no credential_ref column and no account uniqueness to
    // exercise exact public-column-only lookup and damaged-schema ambiguity.
    connection
        .execute_batch(
            "CREATE TABLE settings(key TEXT,value TEXT);
        CREATE TABLE users(id TEXT,username TEXT,role TEXT);
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
        INSERT INTO users VALUES('fictional-owner','fictional-display','owner');
        CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,
            can_read INTEGER,can_reply INTEGER,enabled INTEGER);
        CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,
            updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));",
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO provider_accounts VALUES(?1,?2,?3,?4,?5,0,?6)",
            params![
                OWNER,
                row.id,
                row.provider,
                row.display_name,
                row.can_read,
                row.enabled
            ],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO provider_accounts VALUES('foreign-owner',?1,'telegram','fictional',1,0,1)",
            [ACCOUNT],
        )
        .unwrap();
    if !user_read {
        connection
            .execute(
                "INSERT INTO user_preferences VALUES(?1,'capability:read','false',0)",
                [OWNER],
            )
            .unwrap();
    }
    connection.execute_batch("PRAGMA query_only=ON;").unwrap();
    ReadStore { connection }
}
fn receipt(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    let matched = configured_service_match("Bearer fictional-match", "fictional-match")
        .unwrap()
        .unwrap();
    store.observe_configured_owner(matched).unwrap()
}
fn mutate(store: &ReadStore, sql: &str) {
    store
        .connection
        .execute_batch("PRAGMA query_only=OFF;")
        .unwrap();
    store.connection.execute_batch(sql).unwrap();
    store
        .connection
        .execute_batch("PRAGMA query_only=ON;")
        .unwrap();
}
#[test]
fn exact_legacy_registered_telegram_read_predicate() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/configured_telegram_account_read.json"
    ))
    .unwrap();
    for case in cases {
        let row = row(
            case["provider"].as_str().unwrap(),
            case["enabled"].as_bool().unwrap(),
            case["read"].as_bool().unwrap(),
        );
        let store = fixture(&row, case["user_read"].as_bool().unwrap());
        let owner = receipt(&store);
        let got = store.observe_configured_telegram_read_account(&owner, &row);
        let observed = match got {
            Ok(facts) => {
                assert_eq!(facts.recheck_same_account(&store, &owner, &row), Ok(()));
                "observed"
            }
            Err(TelegramAccountReadError::AccountOrUserReadDisabled) => "disabled",
            Err(TelegramAccountReadError::NotTelegram) => "not_telegram",
            Err(e) => panic!("unexpected {e:?}"),
        };
        assert_eq!(observed, case["expected"].as_str().unwrap(), "{case}");
    }
}
#[test]
fn same_receipt_store_row_and_preferences_rechecked() {
    use TelegramAccountReadError::*;
    let row = row("telegram", true, true);
    let store = fixture(&row, true);
    let owner = receipt(&store);
    let another_owner_receipt = receipt(&store);
    let second = fixture(&row, true);
    let before: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    let facts = store
        .observe_configured_telegram_read_account(&owner, &row)
        .unwrap();
    assert_eq!(
        facts.recheck_same_account(&second, &owner, &row),
        Err(ScopeMismatch)
    );
    assert_eq!(
        facts.recheck_same_account(&store, &another_owner_receipt, &row),
        Err(ScopeMismatch)
    );
    let after: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    assert_eq!(before, after);
    mutate(
        &store,
        "INSERT INTO user_preferences VALUES('fictional-owner','capability:read','false',0);",
    );
    assert_eq!(
        facts.recheck_same_account(&store, &owner, &row),
        Err(CapabilityChanged)
    );
    mutate(&store,"DELETE FROM user_preferences; UPDATE provider_accounts SET display_name='changed' WHERE user_id='fictional-owner';");
    assert_eq!(
        facts.recheck_same_account(&store, &owner, &row),
        Err(RowChanged)
    );
}
#[test]
fn missing_ambiguous_or_no_longer_current_owner_refused() {
    use TelegramAccountReadError::*;
    let row = row("telegram", true, true);
    let store = fixture(&row, true);
    let owner = receipt(&store);
    mutate(&store,"INSERT INTO provider_accounts SELECT * FROM provider_accounts WHERE user_id='fictional-owner';");
    assert!(matches!(
        store.observe_configured_telegram_read_account(&owner, &row),
        Err(AmbiguousAccount)
    ));
    mutate(
        &store,
        "DELETE FROM provider_accounts WHERE user_id='fictional-owner';",
    );
    assert!(matches!(
        store.observe_configured_telegram_read_account(&owner, &row),
        Err(MissingAccount)
    ));
    mutate(
        &store,
        "UPDATE users SET username='changed' WHERE id='fictional-owner';",
    );
    assert!(matches!(
        store.observe_configured_telegram_read_account(&owner, &row),
        Err(OwnerUnavailable)
    ));
}
