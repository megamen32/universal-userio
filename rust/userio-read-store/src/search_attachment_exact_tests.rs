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

// Only synthetic tests can assemble the fact. No production authority is
// supplied by this helper or inferred from the request.
fn fixture_fact<'a, 'r>(
    owner: &'a AdmittedOwner<'a>,
    capabilities: VerifiedCapabilityMask,
    scope: ExactTextScope<'r>,
    query: &'r str,
    limit: i64,
    offset: i64,
) -> VerifiedAttachmentRead<'a, 'r> {
    VerifiedAttachmentRead {
        owner,
        capabilities,
        scope,
        query,
        limit,
        offset,
    }
}

fn full_scope() -> ExactTextScope<'static> {
    ExactTextScope {
        source: None,
        account_ref: None,
        conversation_ids: None,
    }
}

fn selected_scope() -> ExactTextScope<'static> {
    ExactTextScope {
        source: Some("telegram"),
        account_ref: Some("telegram:10"),
        conversation_ids: Some(&["same"]),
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
        let fact = fixture_fact(
            &owner,
            mask(true, true),
            scope,
            "needle gamma",
            case["limit"].as_i64().unwrap(),
            case["offset"].as_i64().unwrap(),
        );
        let page = store.indexed_exact_attachment_page(&fact).unwrap();
        assert_eq!(
            json!(page
                .iter()
                .map(|c| c.locator().document_id)
                .collect::<Vec<_>>()),
            case["expected"]
        );
        for c in &page {
            assert!(store.revalidate_indexed_exact_attachment(&fact, c).unwrap());
        }
    }
}

#[test]
fn explicit_read_and_download_required_before_storage_or_query() {
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    for capabilities in [mask(false, true), mask(true, false), mask(false, false)] {
        let fact = fixture_fact(&owner, capabilities, full_scope(), "needle gamma", 1, 0);
        assert!(matches!(
            store.indexed_exact_attachment_page(&fact),
            Err(ExactAttachmentError::NotAuthorized)
        ));
    }
    let unsupported = fixture_fact(&owner, mask(true, true), full_scope(), "ab cd", 1, 0);
    assert!(matches!(
        store.indexed_exact_attachment_page(&unsupported),
        Err(ExactAttachmentError::UnsupportedUnindexed)
    ));
}

#[test]
fn revalidation_refuses_other_fact_before_sql_and_removed_current_attachment() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let fact = fixture_fact(
        &owner,
        mask(true, true),
        selected_scope(),
        "needle gamma",
        1,
        0,
    );
    let mut page = store.indexed_exact_attachment_page(&fact).unwrap();
    let candidate = page.pop().unwrap();
    let foreign = AdmittedOwner::from_admission("fixture-b").unwrap();
    let other_owner = fixture_fact(
        &foreign,
        mask(true, true),
        selected_scope(),
        "needle gamma",
        1,
        0,
    );
    let other_scope = fixture_fact(&owner, mask(true, true), full_scope(), "needle gamma", 1, 0);
    let other_query = fixture_fact(&owner, mask(true, true), selected_scope(), "needle", 1, 0);
    let other_page = fixture_fact(
        &owner,
        mask(true, true),
        selected_scope(),
        "needle gamma",
        2,
        0,
    );
    let no_download = fixture_fact(
        &owner,
        mask(true, false),
        selected_scope(),
        "needle gamma",
        1,
        0,
    );
    let equal_but_distinct = fixture_fact(
        &owner,
        mask(true, true),
        selected_scope(),
        "needle gamma",
        1,
        0,
    );
    let no_schema = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let other_store = fixture();
    // Same exact fact and identical fictional rows in another store still
    // cannot revalidate a candidate from the original opened store.
    assert!(matches!(
        other_store.revalidate_indexed_exact_attachment(&fact, &candidate),
        Err(ExactAttachmentError::NotAuthorized)
    ));
    assert!(matches!(
        no_schema.revalidate_indexed_exact_attachment(&fact, &candidate),
        Err(ExactAttachmentError::NotAuthorized)
    ));
    assert!(store
        .revalidate_indexed_exact_attachment(&fact, &candidate)
        .unwrap());
    // These are rejected before attempting even a missing-table query. The
    // locator cannot be paired with another owner's mask, wider scope, changed
    // query or a merely equal-looking independently assembled admission.
    for wrong in [
        &other_owner,
        &other_scope,
        &other_query,
        &other_page,
        &no_download,
        &equal_but_distinct,
    ] {
        assert!(matches!(
            no_schema.revalidate_indexed_exact_attachment(wrong, &candidate),
            Err(ExactAttachmentError::NotAuthorized)
        ));
    }
    store.connection.execute_batch("DELETE FROM message_attachments WHERE user_id='fixture-a' AND source='telegram' AND message_id='m11';").unwrap();
    assert!(!store
        .revalidate_indexed_exact_attachment(&fact, &candidate)
        .unwrap());
}

fn combined_fixture() -> ReadStore {
    let store = fixture();
    store
        .connection
        .execute_batch(include_str!("../tests/fixtures/search_exact_union.sql"))
        .unwrap();
    store
}

#[test]
fn combined_page_uses_one_global_deduplicated_order_and_exact_scope() {
    let store = combined_fixture();
    store
        .connection
        .execute_batch("PRAGMA query_only=ON;")
        .unwrap();
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let expected: Value =
        serde_json::from_str(include_str!("../tests/fixtures/search_exact_union.json")).unwrap();
    for bucket in expected["buckets"].as_array().unwrap() {
        let ids = bucket["ids"]
            .as_array()
            .map(|ids| ids.iter().map(|i| i.as_str().unwrap()).collect::<Vec<_>>());
        for page in bucket["pages"].as_array().unwrap() {
            let scope = ExactTextScope {
                source: bucket["source"].as_str(),
                account_ref: bucket["account"].as_str(),
                conversation_ids: ids.as_deref(),
            };
            let fact = fixture_fact(
                &owner,
                mask(true, true),
                scope,
                "needle gamma",
                page["limit"].as_i64().unwrap(),
                page["offset"].as_i64().unwrap(),
            );
            let actual = store.indexed_exact_combined_page(&fact).unwrap();
            assert_eq!(
                json!(actual
                    .iter()
                    .map(|c| c.locator().document_id)
                    .collect::<Vec<_>>()),
                page["expected"],
                "{}",
                bucket["name"]
            );
            for candidate in &actual {
                assert!(store
                    .revalidate_indexed_exact_combined(&fact, candidate)
                    .unwrap());
            }
        }
    }
}

#[test]
fn combined_page_requires_original_capabilities_before_storage() {
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let no_schema = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    for caps in [mask(false, true), mask(true, false), mask(false, false)] {
        let fact = fixture_fact(&owner, caps, full_scope(), "needle gamma", 1, 0);
        assert!(matches!(
            no_schema.indexed_exact_combined_page(&fact),
            Err(ExactAttachmentError::NotAuthorized)
        ));
    }
    let empty = fixture_fact(&owner, mask(true, true), full_scope(), "", 1, 0);
    assert!(no_schema
        .indexed_exact_combined_page(&empty)
        .unwrap()
        .is_empty());
    let short = fixture_fact(&owner, mask(true, true), full_scope(), "ab cd", 1, 0);
    assert!(matches!(
        no_schema.indexed_exact_combined_page(&short),
        Err(ExactAttachmentError::UnsupportedUnindexed)
    ));
    let invalid = fixture_fact(
        &owner,
        mask(true, true),
        full_scope(),
        "needle gamma",
        201,
        0,
    );
    assert!(matches!(
        no_schema.indexed_exact_combined_page(&invalid),
        Err(ExactAttachmentError::InvalidScopeOrPage)
    ));
}

#[test]
fn combined_recheck_binds_fact_and_store_and_keeps_only_current_matching_arm() {
    let store = combined_fixture();
    let other = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let owner = AdmittedOwner::from_admission("fixture-a").unwrap();
    let fact = fixture_fact(
        &owner,
        mask(true, true),
        full_scope(),
        "needle gamma",
        200,
        0,
    );
    let same_values = fixture_fact(
        &owner,
        mask(true, true),
        full_scope(),
        "needle gamma",
        200,
        0,
    );
    let page = store.indexed_exact_combined_page(&fact).unwrap();
    let both = page
        .iter()
        .find(|c| c.locator().document_id == 101)
        .unwrap();
    let attachment_only = page
        .iter()
        .find(|c| c.locator().document_id == 103)
        .unwrap();
    let body_only = page
        .iter()
        .find(|c| c.locator().document_id == 102)
        .unwrap();
    assert!(matches!(
        store.revalidate_indexed_exact_combined(&same_values, both),
        Err(ExactAttachmentError::NotAuthorized)
    ));
    assert!(matches!(
        other.revalidate_indexed_exact_combined(&fact, both),
        Err(ExactAttachmentError::NotAuthorized)
    ));
    store.connection.execute_batch("DELETE FROM message_attachments WHERE user_id='fixture-a' AND source='telegram' AND message_id='m11';").unwrap();
    assert!(store
        .revalidate_indexed_exact_combined(&fact, both)
        .unwrap());
    store.connection.execute_batch("DELETE FROM message_attachments WHERE user_id='fixture-a' AND source='telegram' AND message_id='m13';").unwrap();
    assert!(!store
        .revalidate_indexed_exact_combined(&fact, attachment_only)
        .unwrap());
    // An orphaned indexed attachment is not a current attachment match.
    store.connection.execute_batch("INSERT INTO attachment_search_text VALUES('fixture-a','telegram','m13',0,'needle gamma');").unwrap();
    assert!(!store
        .revalidate_indexed_exact_combined(&fact, attachment_only)
        .unwrap());
    store
        .connection
        .execute_batch("UPDATE messages SET deleted_at=99 WHERE rowid=12;")
        .unwrap();
    assert!(!store
        .revalidate_indexed_exact_combined(&fact, body_only)
        .unwrap());
}
