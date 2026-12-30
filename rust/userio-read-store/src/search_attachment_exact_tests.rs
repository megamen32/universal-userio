use super::*;
use rusqlite::Connection;
use serde_json::Value;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/search_exact_page.sql"))
        .unwrap();
    connection
        .execute_batch(include_str!(
            "../tests/fixtures/search_attachment_exact.sql"
        ))
        .unwrap();
    ReadStore { connection }
}

fn mask(read: bool, download: bool) -> VerifiedCapabilityMask {
    VerifiedCapabilityMask {
        read,
        send: false,
        download,
    }
}

#[test]
fn same_owner_attachment_candidates_follow_reference_order_and_scope() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/search_attachment_exact.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let ids = case["ids"]
            .as_array()
            .map(|ids| ids.iter().map(|i| i.as_str().unwrap()).collect::<Vec<_>>());
        let scope = ExactTextScope {
            source: case["source"].as_str(),
            account_ref: case["account"].as_str(),
            conversation_ids: ids.as_deref(),
        };
        let page = store
            .indexed_exact_attachment_page(
                &owner,
                &mask(true, true),
                &scope,
                "needle gamma",
                case["limit"].as_i64().unwrap(),
                case["offset"].as_i64().unwrap(),
            )
            .unwrap();
        assert_eq!(
            json!(page.iter().map(|c| c.document_id).collect::<Vec<_>>()),
            case["expected"]
        );
        for c in &page {
            assert!(store
                .revalidate_indexed_exact_attachment(
                    &owner,
                    &mask(true, true),
                    &scope,
                    "needle gamma",
                    c
                )
                .unwrap());
        }
    }
}

#[test]
fn explicit_read_and_download_required_before_storage_or_query() {
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let scope = ExactTextScope {
        source: None,
        account_ref: None,
        conversation_ids: None,
    };
    for fact in [mask(false, true), mask(true, false), mask(false, false)] {
        assert!(matches!(
            store.indexed_exact_attachment_page(&owner, &fact, &scope, "needle gamma", 1, 0),
            Err(ExactAttachmentError::NotAuthorized)
        ));
    }
    assert!(matches!(
        store.indexed_exact_attachment_page(&owner, &mask(true, true), &scope, "ab cd", 1, 0),
        Err(ExactAttachmentError::UnsupportedUnindexed)
    ));
}

#[test]
fn revalidation_refuses_removed_current_attachment_or_changed_scope() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let scope = ExactTextScope {
        source: Some("telegram"),
        account_ref: Some("telegram:10"),
        conversation_ids: Some(&["same"]),
    };
    let fact = mask(true, true);
    let mut page = store
        .indexed_exact_attachment_page(&owner, &fact, &scope, "needle gamma", 1, 0)
        .unwrap();
    let candidate = page.pop().unwrap();
    let foreign = AdmittedOwner::from_admission("fixture-b").unwrap();
    assert!(!store
        .revalidate_indexed_exact_attachment(&foreign, &fact, &scope, "needle gamma", &candidate)
        .unwrap());
    store.connection.execute_batch("DELETE FROM message_attachments WHERE user_id='fixture-a' AND source='telegram' AND message_id='m11';").unwrap();
    assert!(!store
        .revalidate_indexed_exact_attachment(&owner, &fact, &scope, "needle gamma", &candidate)
        .unwrap());
}
