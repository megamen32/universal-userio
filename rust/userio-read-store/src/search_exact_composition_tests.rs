use super::*;
use rusqlite::Connection;
fn fixture() -> (ReadStore, Value) {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/search_exact_composition.sql"
    ))
    .unwrap();
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    let cases: Value = Value::Array(
        [
            include_str!("../tests/fixtures/search_exact_composition.json"),
            include_str!("../tests/fixtures/search_exact_composition_filters.json"),
        ]
        .into_iter()
        .flat_map(|fixture| serde_json::from_str::<Vec<Value>>(fixture).unwrap())
        .collect(),
    );
    (ReadStore { connection: db }, cases)
}
fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap()
}
#[test]
fn exact_existing_supported_page_full_projection() {
    let (db, fixture) = fixture();
    for case in fixture.as_array().unwrap() {
        let owner = AdmittedOwner::from_admission(text(case, "owner")).unwrap();
        let ids: Option<Vec<_>> = case["conversation_ids"]
            .as_array()
            .map(|a| a.iter().map(|v| v.as_str().unwrap()).collect());
        let scope = ExactTextScope {
            source: case["source"].as_str(),
            account_ref: case["account_ref"].as_str(),
            conversation_ids: ids.as_deref(),
        };
        let result = db.exact_search_text_page(
            &owner,
            scope,
            text(case, "query"),
            case["limit"].as_i64().unwrap(),
            case["offset"].as_i64().unwrap(),
            text(case, "base_url"),
        );
        if let Some(error) = case["native_error"].as_str() {
            assert!(
                matches!(result,Err(ExactSearchError::Projection(e)) if e==error),
                "{}",
                case["name"]
            );
        } else {
            assert_eq!(
                serde_json::json!(result.unwrap()),
                case["expected_native"],
                "{}",
                case["name"]
            );
        }
    }
}
#[test]
fn selected_rank_ids_are_actual_same_page_and_not_foreign_alias_or_deleted() {
    let (db, _) = fixture();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let scope = || ExactTextScope {
        source: Some("telegram"),
        account_ref: None,
        conversation_ids: None,
    };
    let page = db
        .exact_search_text_page_with_rank(
            &owner,
            scope(),
            "alpha beta",
            20,
            0,
            "https://fixture.invalid",
        )
        .unwrap();
    assert_eq!(page.selected_rowids(), &[13, 10]);
    let old_page = db
        .exact_search_text_page(
            &owner,
            scope(),
            "alpha beta",
            20,
            0,
            "https://fixture.invalid",
        )
        .unwrap();
    assert_eq!(page.results, old_page);
    let page = db
        .exact_search_text_page_with_rank(
            &owner,
            scope(),
            "alpha beta",
            1,
            1,
            "https://fixture.invalid",
        )
        .unwrap();
    assert_eq!(page.selected_rowids(), &[10]);
}

#[test]
fn original_exact_locators_recheck_current_rows_without_refill_or_foreign_snapshot() {
    let (db, _) = fixture();
    db.connection.execute_batch("PRAGMA query_only=OFF;
            CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
            CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,reason TEXT,PRIMARY KEY(user_id,conversation_id));
            CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,reason TEXT,PRIMARY KEY(user_id,conversation_id));
            CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(user_id,key));
            INSERT INTO workspace_chat_rules VALUES('fixture-owner','chat','ignore','fictional rule');
            PRAGMA query_only=ON;").unwrap();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let scope = || ExactTextScope {
        source: Some("telegram"),
        account_ref: None,
        conversation_ids: None,
    };
    let single = db
        .exact_search_text_page_with_rank(
            &owner,
            scope(),
            "alpha beta",
            1,
            0,
            "https://fixture.invalid",
        )
        .unwrap();
    let page = db
        .exact_search_text_page_with_rank(
            &owner,
            scope(),
            "alpha beta",
            2,
            0,
            "https://fixture.invalid",
        )
        .unwrap();
    assert_eq!(single.selected_rowids(), &[13]);
    assert_eq!(page.selected_rowids(), &[13, 10]);
    // Only fictional rows: leave old indexed text behind for 13 and add
    // a newer matching candidate. The original page must never reselect.
    db.connection.execute_batch("PRAGMA query_only=OFF;
            UPDATE messages SET body='changed unrelated' WHERE rowid=13;
            INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,sender,received_at,deleted_at,direction,provider_thread_id,provider_reply_to)
            VALUES(20,'fixture-owner','telegram','telegram:a|42:20','chat','alpha beta','Fictional new',200,NULL,'incoming','','');
            INSERT INTO search_documents VALUES(120,'fixture-owner','chat','message',20,'alpha beta fictional new');
            INSERT INTO search_fts(rowid,text) VALUES(120,'alpha beta fictional new');
            PRAGMA query_only=ON;").unwrap();
    let snapshot = db.connection.unchecked_transaction().unwrap();
    assert!(single
        .project_rechecked_selected_in_snapshot(&owner, &snapshot, ReadCapabilityFact::Enabled)
        .unwrap()
        .is_empty());
    let current = page
        .project_rechecked_selected_in_snapshot(&owner, &snapshot, ReadCapabilityFact::Enabled)
        .unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0]["message_id"], "telegram:a|42:1");
    assert_eq!(current[0]["match_type"], "exact");
    assert_eq!(current[0]["analysis_policy"]["allowed"], false);
    assert!(page
        .project_rechecked_selected_in_snapshot(&owner, &snapshot, ReadCapabilityFact::Disabled)
        .is_err());
    let foreign = AdmittedOwner::from_admission("other-owner").unwrap();
    assert!(page
        .project_rechecked_selected_in_snapshot(&foreign, &snapshot, ReadCapabilityFact::Enabled)
        .is_err());
    let (other, _) = fixture();
    let other_snapshot = other.connection.unchecked_transaction().unwrap();
    assert!(page
        .project_rechecked_selected_in_snapshot(
            &owner,
            &other_snapshot,
            ReadCapabilityFact::Enabled
        )
        .is_err());
    other_snapshot.rollback().unwrap();
    snapshot.rollback().unwrap();
}

#[test]
fn unsupported_short_never_falls_back_to_unindexed_database() {
    let db = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let scope = ExactTextScope {
        source: None,
        account_ref: None,
        conversation_ids: None,
    };
    assert!(matches!(
        db.exact_search_text_page(&owner, scope, "ab", 20, 0, ""),
        Err(ExactSearchError::UnsupportedUnindexed)
    ));
}
