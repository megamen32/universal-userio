use super::super::PublicAccountRow;
use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::VerifiedConfiguredOwner, ReadStore,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::ffi::OsString;

fn store() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE settings(key TEXT,value TEXT);
        CREATE TABLE users(id TEXT,username TEXT,role TEXT);
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
        INSERT INTO users VALUES('fictional-owner','fictional-display','owner');
        CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,
            can_read INTEGER,can_reply INTEGER,enabled INTEGER);
        INSERT INTO provider_accounts VALUES('fictional-owner','fictional-account','telegram','fictional',1,0,1);
        CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,
            updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
        PRAGMA query_only=ON;").unwrap();
    ReadStore { connection }
}
fn owner(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    let matched = configured_service_match("Bearer fictional-match", "fictional-match")
        .unwrap()
        .unwrap();
    store.observe_configured_owner(matched).unwrap()
}
fn row() -> PublicAccountRow {
    PublicAccountRow {
        id: "fictional-account".into(),
        provider: "telegram".into(),
        display_name: "fictional".into(),
        can_read: true,
        can_reply: false,
        enabled: true,
    }
}
fn selected(raw: &Value, declared: &[&str]) -> SelectedRegistryProcessConfig {
    let mut names = Vec::new();
    let result = snapshot::select_process(
        |name| {
            names.push(name.to_owned());
            Ok(Some(OsString::from(raw.to_string())))
        },
        declared,
    )
    .ok()
    .unwrap();
    assert_eq!(names, ["USERIO_CONNECTORS_V1"]);
    result
}

#[test]
fn legacy_config_group_metadata_and_conservative_unique_binding_reference() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/configured_telegram_registry_entry.json"
    ))
    .unwrap();
    let store = store();
    let owner = owner(&store);
    let account = store
        .observe_configured_telegram_read_account(&owner, &row())
        .unwrap();
    for case in cases {
        let declared: Vec<&str> = case["declared"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let snapshot = selected(&case["entries"], &declared);
        let got = match account.retain_unique_registry_entry(&snapshot) {
            Ok(entry) => {
                assert_eq!(entry.recheck_same_entry(&account, &snapshot), Ok(()));
                json!({"slot":entry.entry.slot,"max_bytes":entry.entry.max_bytes,"max_index":entry.entry.max_index})
            }
            Err(RegistryEntryError::MissingBinding) => json!({"error":"missing"}),
            Err(RegistryEntryError::AmbiguousEntry) => json!({"error":"ambiguous"}),
            Err(RegistryEntryError::NotHttpEntry) => json!({"error":"local"}),
            Err(e) => panic!("unexpected fixture {e:?}"),
        };
        assert_eq!(got, case["expected"], "{case}");
    }
}

#[test]
fn same_receipt_and_snapshot_not_equal_replacement_required() {
    let store = store();
    let owner = owner(&store);
    let account = store
        .observe_configured_telegram_read_account(&owner, &row())
        .unwrap();
    let other_account = store
        .observe_configured_telegram_read_account(&owner, &row())
        .unwrap();
    let raw = json!([{"user_id":"fictional-owner","account_ref":"fictional-account",
        "url":"fictional-endpoint","token_file":"fictional-reference"}]);
    let first = selected(&raw, &[]);
    let other = selected(&raw, &[]);
    let retained = account.retain_unique_registry_entry(&first).unwrap();
    assert_eq!(
        retained.recheck_same_entry(&other_account, &first),
        Err(RegistryEntryError::ScopeMismatch)
    );
    assert_eq!(
        retained.recheck_same_entry(&account, &other),
        Err(RegistryEntryError::ScopeMismatch)
    );
    store
        .connection
        .execute_batch(
            "PRAGMA query_only=OFF;
        UPDATE provider_accounts SET display_name='changed';PRAGMA query_only=ON;",
        )
        .unwrap();
    assert!(matches!(
        retained.recheck_same_entry(&account, &first),
        Err(RegistryEntryError::Account(_))
    ));
}

#[test]
fn unique_slot_derived_from_exact_owner_account_not_first_foreign_or_guessed() {
    let store = store();
    let owner = owner(&store);
    let account = store
        .observe_configured_telegram_read_account(&owner, &row())
        .unwrap();
    let foreign = json!({"user_id":"foreign","account_ref":"fictional-account",
        "url":"foreign-endpoint","token_file":"foreign-reference"});
    let exact = json!({"user_id":"fictional-owner","account_ref":"fictional-account",
        "url":"fictional-endpoint","token_file":"fictional-reference",
        "http_download_max_bytes":17,"http_download_max_index":3});
    let snapshot = selected(&json!([foreign, exact.clone()]), &[]);
    let retained = account.retain_unique_registry_entry(&snapshot).unwrap();
    assert_eq!(
        (
            retained.entry.slot,
            retained.entry.max_bytes,
            retained.entry.max_index
        ),
        (1, 17, 3)
    );
    let ambiguous = selected(&json!([exact.clone(), exact]), &[]);
    assert!(matches!(
        account.retain_unique_registry_entry(&ambiguous),
        Err(RegistryEntryError::AmbiguousEntry)
    ));
}
