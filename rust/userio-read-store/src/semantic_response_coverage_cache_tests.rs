use super::super::super::super::super::super::tests::{
    configured_metadata::configured_fixture, Fixture,
};
use super::super::super::tests::{register, retained, setup, HEADERS, OWNER};
use super::*;
use rusqlite::Connection;
use std::{path::Path, time::Duration};

fn defaults() -> SelectedSemanticQueryDefaults {
    select_semantic_defaults(|name| match name {
        "USERIO_SEARCH_QDRANT_URL" => Some("fixture-q".into()),
        "USERIO_SEARCH_QDRANT_COLLECTION" => Some("fictional-cache-collection".into()),
        "USERIO_SEARCH_EMBEDDING_URL" => Some("fixture-e".into()),
        "USERIO_SEARCH_EMBEDDING_MODEL" => Some("fixture-m".into()),
        "USERIO_SEARCH_SEMANTIC_ENABLED" => Some("YES".into()),
        _ => None,
    })
    .unwrap()
}

pub(super) fn seed(path: &Path, defaults: &SelectedSemanticQueryDefaults) {
    setup(path);
    register(path, OWNER, defaults);
    let db = Connection::open(path).unwrap();
    db.execute_batch("CREATE TABLE search_vector_state_v2(user_id TEXT,fingerprint TEXT,message_rowid INTEGER,conversation_id TEXT,state TEXT,chunks INTEGER,PRIMARY KEY(user_id,fingerprint,message_rowid));
       CREATE TABLE search_vector_queue_v2(user_id TEXT,fingerprint TEXT,message_rowid INTEGER,PRIMARY KEY(user_id,fingerprint,message_rowid));
       INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at) VALUES
         ('fictional-configured-owner','a','key-a','route','telegram','Fictional A',1),
         ('fictional-configured-owner','b','key-b','route','telegram','Fictional B',1),
         ('fictional-other-owner','a','key-a','route','telegram','Foreign A',1);
       INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,received_at) VALUES
         (10,'fictional-configured-owner','telegram','m10','a','fictional sender','toy text A',1),
         (11,'fictional-configured-owner','telegram','m11','b','fictional sender','toy text B',1),
         (12,'fictional-other-owner','telegram','m12','a','fictional sender','toy foreign',2);
       UPDATE search_vector_namespace_v2 SET checkpoint=7 WHERE user_id='fictional-configured-owner';
       INSERT INTO search_vector_state_v2 SELECT user_id,fingerprint,10,'a','indexed',2 FROM search_vector_namespace_v2 WHERE user_id='fictional-configured-owner';").unwrap();
}

const ROUTE: &str = "/v1/search?q=fixture&scope=message&mode=semantic&conversation_ids=a,a";

#[test]
fn actual_retained_cache_valid_hits_no_counts_and_expiry_fails_missing_fixture_tables() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "semantic-cache-hit.sqlite");
    let defaults = defaults();
    seed(&path, &defaults);
    let runtime = retained(&path);
    let bound = runtime
        .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
        .unwrap();
    let request = runtime
        .prepare_with_selected_semantic_defaults(&bound, &defaults)
        .unwrap();
    let at = Instant::now();
    let fresh = request
        .observe_response_coverage_with_clock(
            &defaults,
            || at,
            || request.recheck_with_defaults(&defaults),
        )
        .unwrap();
    assert_eq!((fresh.text.0.messages, fresh.text.0.conversations), (2, 2));
    assert_eq!(
        (
            fresh.global.0.live,
            fresh.global.0.indexed,
            fresh.global.0.checkpoint
        ),
        (2, 1, 7)
    );
    assert_eq!(fresh.scoped.unwrap().0.live, 1);
    assert!(matches!(fresh.text.1, CoverageAge::Fresh));
    let (verified, _) = bound.rechecked_metadata_inputs(&runtime).unwrap();
    let (handle, _) = runtime.retained_pair();
    let owner = AdmittedOwner::from_admission(
        verified
            .current_identity(handle.service().store())
            .unwrap()
            .user_id(),
    )
    .unwrap();
    let projected = fresh
        .project_coverage(&request, &owner, &["a", "a"])
        .unwrap();
    assert_eq!(projected["scope"]["scope_conversations"], 2);
    assert!(fresh.project_coverage(&request, &owner, &["a"]).is_err());
    let separate_bound = runtime
        .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
        .unwrap();
    let separate_request = runtime
        .prepare_with_selected_semantic_defaults(&separate_bound, &defaults)
        .unwrap();
    assert!(fresh
        .project_coverage(&separate_request, &owner, &["a", "a"])
        .is_err());
    // Drop synthetic count tables only. A single fresh COUNT would fail;
    // exact current owner/capability/config/namespace remain present.
    Connection::open(&path).unwrap().execute_batch("DROP TABLE messages; DROP TABLE search_vector_state_v2; DROP TABLE search_vector_queue_v2;").unwrap();
    let cached = request
        .observe_response_coverage_with_clock(
            &defaults,
            || at + Duration::from_millis(29_999),
            || request.recheck_with_defaults(&defaults),
        )
        .unwrap();
    assert!(matches!(cached.text.1, CoverageAge::Cached(29)));
    assert!(matches!(cached.global.1, CoverageAge::Cached(29)));
    assert!(matches!(cached.scoped.unwrap().1, CoverageAge::Cached(29)));
    assert!(request
        .observe_response_coverage_with_clock(
            &defaults,
            || at + Duration::from_secs(30),
            || request.recheck_with_defaults(&defaults)
        )
        .is_err());
}

#[test]
fn current_namespace_and_capability_rechecked_before_cache_reuse_and_scope_key_exact() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "semantic-cache-scope.sqlite");
    let defaults = defaults();
    seed(&path, &defaults);
    let runtime = retained(&path);
    let bound = runtime
        .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
        .unwrap();
    let request = runtime
        .prepare_with_selected_semantic_defaults(&bound, &defaults)
        .unwrap();
    let at = Instant::now();
    let mut tick = 0;
    request
        .observe_response_coverage_with_clock(
            &defaults,
            || {
                let now = at + Duration::from_secs(tick);
                tick += 1;
                now
            },
            || request.recheck_with_defaults(&defaults),
        )
        .unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute("INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,received_at) VALUES(20,?1,'telegram','new','b','fictional sender','new toy',3)",[OWNER]).unwrap();
    let other_bound = runtime
        .verify_private_retained_semantic_message(
            "GET",
            "/v1/search?q=fixture&scope=message&mode=semantic&conversation_ids=b",
            &HEADERS,
        )
        .unwrap();
    let other = runtime
        .prepare_with_selected_semantic_defaults(&other_bound, &defaults)
        .unwrap();
    let scoped = other
        .observe_response_coverage_with_clock(
            &defaults,
            || at + Duration::from_secs(3),
            || other.recheck_with_defaults(&defaults),
        )
        .unwrap();
    assert_eq!(scoped.text.0.messages, 2);
    assert_eq!(scoped.global.0.live, 2);
    assert_eq!(scoped.scoped.unwrap().0.live, 2);
    assert!(matches!(scoped.text.1, CoverageAge::Cached(3)));
    assert!(matches!(scoped.global.1, CoverageAge::Cached(2)));
    assert!(matches!(scoped.scoped.unwrap().1, CoverageAge::Fresh));
    let expiry = request
        .observe_response_coverage_with_clock(
            &defaults,
            || at + Duration::from_secs(30),
            || request.recheck_with_defaults(&defaults),
        )
        .unwrap();
    assert_eq!(expiry.text.0.messages, 3);
    assert!(matches!(expiry.text.1, CoverageAge::Fresh));
    assert!(matches!(expiry.global.1, CoverageAge::Cached(29)));
    assert!(matches!(expiry.scoped.unwrap().1, CoverageAge::Cached(28)));
    db.execute(
        "UPDATE user_preferences SET value='0' WHERE user_id=?1 AND key='capability:read'",
        [OWNER],
    )
    .unwrap();
    assert!(request
        .observe_response_coverage_with_clock(
            &defaults,
            || at + Duration::from_secs(31),
            || request.recheck_with_defaults(&defaults)
        )
        .is_err());
    db.execute(
        "UPDATE user_preferences SET value='1' WHERE user_id=?1 AND key='capability:read'",
        [OWNER],
    )
    .unwrap();
    db.execute("UPDATE search_vector_namespace_v2 SET fingerprint='dddddddddddddddddddddddddddddddd' WHERE user_id=?1",[OWNER]).unwrap();
    assert!(request
        .observe_response_coverage_with_clock(
            &defaults,
            || at + Duration::from_secs(31),
            || request.recheck_with_defaults(&defaults)
        )
        .is_err());
}

#[test]
fn failed_post_recheck_does_not_publish_any_pending_kind() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "semantic-cache-failed-publish.sqlite");
    let defaults = defaults();
    seed(&path, &defaults);
    let runtime = retained(&path);
    let bound = runtime
        .verify_private_retained_semantic_message("GET", ROUTE, &HEADERS)
        .unwrap();
    let request = runtime
        .prepare_with_selected_semantic_defaults(&bound, &defaults)
        .unwrap();
    let at = Instant::now();
    let mut check = 0;
    let refused = request.observe_response_coverage_with_clock(
        &defaults,
        || at,
        || {
            check += 1;
            if check == 1 {
                request.recheck_with_defaults(&defaults)
            } else {
                Err(SemanticQueryPreparationError::Changed)
            }
        },
    );
    assert!(refused.is_err());
    let fresh = request
        .observe_response_coverage_with_clock(
            &defaults,
            || at + Duration::from_secs(1),
            || request.recheck_with_defaults(&defaults),
        )
        .unwrap();
    assert!(matches!(fresh.text.1, CoverageAge::Fresh));
    assert!(matches!(fresh.global.1, CoverageAge::Fresh));
    assert!(matches!(fresh.scoped.unwrap().1, CoverageAge::Fresh));
}
