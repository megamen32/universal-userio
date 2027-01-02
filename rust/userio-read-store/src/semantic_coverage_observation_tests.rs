use super::*;
use rusqlite::Connection;

const FP: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/semantic_coverage_observation.sql"
    ))
    .unwrap();
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    db
}

#[test]
fn actual_legacy_global_duplicate_scope_and_pending_fallback_counts() {
    let db = fixture();
    let snapshot = db.unchecked_transaction().unwrap();
    let coverage = observe_counts(
        &snapshot,
        "fictional-owner",
        FP,
        ObservedOrigin::RegisteredV2,
        &["a", "a"],
    )
    .unwrap();
    let global = coverage.global_facts();
    assert_eq!(
        (
            global.checkpoint,
            global.max_rowid,
            global.live,
            global.indexed,
            global.chunks,
            global.pending,
            global.errors,
            global.partial
        ),
        (12, 20, 4, 3, 9, 7, 2, 1)
    );
    let scope = coverage.scoped_facts(&["a", "a"]).unwrap().unwrap();
    assert_eq!(
        (
            scope.checkpoint,
            scope.max_rowid,
            scope.live,
            scope.indexed,
            scope.chunks,
            scope.pending,
            scope.errors,
            scope.partial
        ),
        (12, 20, 2, 2, 5, 3, 1, 0)
    );
    assert!(matches!(scope.age, CoverageAge::Fresh));
    assert!(coverage.scoped_facts(&["a"]).is_err());
    let b = observe_counts(
        &snapshot,
        "fictional-owner",
        FP,
        ObservedOrigin::RegisteredV2,
        &["b"],
    )
    .unwrap();
    let b = b.scoped_facts(&["b"]).unwrap().unwrap();
    assert_eq!(
        (b.live, b.indexed, b.chunks, b.pending, b.errors, b.partial),
        (1, 1, 4, 2, 0, 1)
    );
    snapshot.rollback().unwrap();
}

#[test]
fn exact_owner_fingerprint_and_checkpoint_absence_only_legacy_origin() {
    let db = fixture();
    let snapshot = db.unchecked_transaction().unwrap();
    let foreign = observe_counts(
        &snapshot,
        "fictional-foreign",
        FP,
        ObservedOrigin::RegisteredV2,
        &[],
    )
    .unwrap();
    assert_eq!(
        (
            foreign.global_facts().checkpoint,
            foreign.global_facts().max_rowid,
            foreign.global_facts().indexed,
            foreign.global_facts().chunks
        ),
        (99, 99, 1, 99)
    );
    assert!(foreign.scoped_facts(&[]).unwrap().is_none());
    let absent = "cccccccccccccccccccccccccccccccc";
    assert!(matches!(
        observe_counts(
            &snapshot,
            "fictional-owner",
            absent,
            ObservedOrigin::RegisteredV2,
            &[]
        ),
        Err(CoverageObservationError::Changed)
    ));
    let legacy = observe_counts(
        &snapshot,
        "fictional-owner",
        absent,
        ObservedOrigin::LegacyFingerprintOnly,
        &[],
    )
    .unwrap();
    assert_eq!(
        (
            legacy.global_facts().checkpoint,
            legacy.global_facts().live,
            legacy.global_facts().indexed
        ),
        (0, 4, 0)
    );
    assert!(matches!(
        observe_counts(
            &snapshot,
            "fictional-owner",
            FP,
            ObservedOrigin::LegacyFingerprintOnly,
            &[]
        ),
        Err(CoverageObservationError::Changed)
    ));
    assert!(observe_counts(
        &snapshot,
        "fictional-owner",
        FP,
        ObservedOrigin::RegisteredV2,
        &[""]
    )
    .is_err());
    snapshot.rollback().unwrap();
}

#[test]
fn actual_retained_namespace_same_snapshot_and_changed_fingerprint_refused() {
    use super::super::super::super::super::tests::{
        configured_metadata::configured_fixture, Fixture,
    };
    use super::super::tests::{register, retained, setup, HEADERS, OWNER};
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "semantic-fresh-coverage.sqlite");
    setup(&path);
    let defaults = select_semantic_defaults(|name| match name {
        "USERIO_SEARCH_QDRANT_URL" => Some("fixture-q".into()),
        "USERIO_SEARCH_QDRANT_COLLECTION" => Some("fictional-coverage".into()),
        "USERIO_SEARCH_EMBEDDING_URL" => Some("fixture-e".into()),
        "USERIO_SEARCH_EMBEDDING_MODEL" => Some("fixture-m".into()),
        "USERIO_SEARCH_SEMANTIC_ENABLED" => Some("YES".into()),
        _ => None,
    })
    .unwrap();
    register(&path, OWNER, &defaults);
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE search_vector_state_v2(user_id TEXT,fingerprint TEXT,message_rowid INTEGER,conversation_id TEXT,state TEXT,chunks INTEGER,PRIMARY KEY(user_id,fingerprint,message_rowid));
       CREATE TABLE search_vector_queue_v2(user_id TEXT,fingerprint TEXT,message_rowid INTEGER,PRIMARY KEY(user_id,fingerprint,message_rowid));
       INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,received_at) VALUES
         (10,'fictional-configured-owner','telegram','fixture-m10','a','fictional sender','toy text',1),
         (11,'fictional-other-owner','telegram','fixture-m11','a','fictional sender','toy foreign',2);
       UPDATE search_vector_namespace_v2 SET checkpoint=7 WHERE user_id='fictional-configured-owner';
       INSERT INTO search_vector_state_v2 SELECT user_id,fingerprint,10,'a','indexed',2 FROM search_vector_namespace_v2 WHERE user_id='fictional-configured-owner';").unwrap();
    let runtime = retained(&path);
    let route = "/v1/search?q=fixture&scope=message&mode=semantic&conversation_ids=a,a";
    let bound = runtime
        .verify_private_retained_semantic_message("GET", route, &HEADERS)
        .unwrap();
    let request = runtime
        .prepare_with_selected_semantic_defaults(&bound, &defaults)
        .unwrap();
    let (retained_runtime, _) = runtime.retained_pair();
    let store = retained_runtime.service().store();
    let snapshot = store.connection.unchecked_transaction().unwrap();
    let coverage = request
        .observe_coverage_with_defaults(&snapshot, &defaults)
        .unwrap();
    let global = coverage.global_facts();
    assert_eq!(
        (
            global.live,
            global.indexed,
            global.chunks,
            global.checkpoint,
            global.max_rowid
        ),
        (1, 1, 2, 7, 10)
    );
    assert_eq!(
        coverage.scoped_facts(&["a", "a"]).unwrap().unwrap().scope,
        &["a", "a"]
    );
    let foreign = retained(&path);
    let (other, _) = foreign.retained_pair();
    let wrong = other
        .service()
        .store()
        .connection
        .unchecked_transaction()
        .unwrap();
    assert!(request
        .observe_coverage_with_defaults(&wrong, &defaults)
        .is_err());
    wrong.rollback().unwrap();
    snapshot.rollback().unwrap();
    db.execute("UPDATE search_vector_namespace_v2 SET fingerprint='dddddddddddddddddddddddddddddddd' WHERE user_id=?1",[OWNER]).unwrap();
    let snapshot = store.connection.unchecked_transaction().unwrap();
    assert!(request
        .observe_coverage_with_defaults(&snapshot, &defaults)
        .is_err());
    snapshot.rollback().unwrap();
}
