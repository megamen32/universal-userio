use super::super::super::super::tests::{configured_metadata::configured_fixture, Fixture};
use super::super::{select_defaults, SelectedCoverageDefaults};
use super::*;
use crate::{
    auth_startup_config::fictional_auth_startup,
    read_process_startup::{combined_selection::fictional_pair, select_startup},
};
use rusqlite::Connection;
use std::{fs, path::Path};

const ROUTE: &str = "/v1/search?q=fixture&scope=message&mode=text&match_type=exact";
const HEADERS: [(&str, &str); 1] = [("authorization", "Bearer fictional-coverage-count")];

fn retained(path: &Path) -> super::super::PrivateCombinedReadRuntime {
    let read = select_startup(|name| match name {
        "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
        "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
        _ => panic!("unexpected fictional selector"),
    })
    .unwrap();
    fictional_pair(
        read,
        fictional_auth_startup("fictional-coverage-count", "").unwrap(),
    )
    .unwrap()
    .open_combined_read_runtime()
    .unwrap()
}

fn unconfigured() -> SelectedCoverageDefaults {
    select_defaults(|_| None).unwrap()
}
fn configured() -> SelectedCoverageDefaults {
    select_defaults(|name| match name {
        "USERIO_SEARCH_QDRANT_URL" => Some("fixture-q".into()),
        "USERIO_SEARCH_QDRANT_COLLECTION" => Some("fixture-c".into()),
        "USERIO_SEARCH_EMBEDDING_URL" => Some("fixture-e".into()),
        "USERIO_SEARCH_EMBEDDING_MODEL" => Some("fixture-m".into()),
        _ => None,
    })
    .unwrap()
}

fn seed(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read';
        UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:download';
        INSERT INTO user_preferences(user_id,key,value,updated_at)
            VALUES('fictional-other-owner','capability:read','1',0),('fictional-other-owner','capability:download','0',0);
        CREATE TABLE IF NOT EXISTS user_search_settings (
            user_id TEXT PRIMARY KEY, qdrant_url TEXT NOT NULL DEFAULT '',qdrant_collection TEXT NOT NULL DEFAULT '',
            embedding_url TEXT NOT NULL DEFAULT '',embedding_model TEXT NOT NULL DEFAULT '',dimensions INTEGER NOT NULL DEFAULT 2048);
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at)
            VALUES('fictional-configured-owner','c1','k1','r','s','sender',1),
                  ('fictional-configured-owner','c2','k2','r','s','sender',1),
                  ('fictional-other-owner','c1','k1','r','s','sender',1);
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,deleted_at)
            VALUES('fictional-configured-owner','s','visible','c1','sender','fixture',1,NULL),
                  ('fictional-configured-owner','s','blank','c1','sender','   ',1,NULL),
                  ('fictional-configured-owner','s','tab','c1','sender',char(9),1,NULL),
                  ('fictional-configured-owner','s','deleted','c1','sender','fixture',1,5),
                  ('fictional-configured-owner','s','empty','c2','sender','',1,NULL),
                  ('fictional-other-owner','s','visible','c1','sender','foreign-fixture',1,NULL);").unwrap();
}

fn add_visible(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(
        "INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at)
        VALUES('fictional-configured-owner','c3','k3','r','s','sender',2);
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at)
        VALUES('fictional-configured-owner','s','new','c3','sender','new-fixture',2);",
    )
    .unwrap();
}

#[test]
fn exact_legacy_two_counts_and_monotonic_ttl_floor_then_refresh() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "coverage-count-ttl.sqlite");
    seed(&path);
    let runtime = retained(&path);
    let first = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    let defaults = unconfigured();
    let config = runtime
        .observe_with_selected_coverage_defaults(&first, &defaults)
        .unwrap();
    let at = Instant::now();
    let fresh = config.observe_text_coverage_with_clock(|| at).unwrap();
    assert_eq!(
        (fresh.owner, fresh.messages, fresh.conversations),
        ("fictional-configured-owner", 2, 2)
    );
    assert_eq!(fresh.fingerprint, None);
    assert!(matches!(fresh.age, CoverageAge::Fresh));
    add_visible(&path);
    let next = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 11.0)
        .unwrap();
    let config = runtime
        .observe_with_selected_coverage_defaults(&next, &defaults)
        .unwrap();
    let cached = config
        .observe_text_coverage_with_clock(|| at + Duration::from_millis(29_999))
        .unwrap();
    assert_eq!((cached.messages, cached.conversations), (2, 2));
    assert!(matches!(cached.age, CoverageAge::Cached(29)));
    let renewed = config
        .observe_text_coverage_with_clock(|| at + TTL)
        .unwrap();
    assert_eq!((renewed.messages, renewed.conversations), (3, 3));
    assert!(matches!(renewed.age, CoverageAge::Fresh));
    let before = fs::read(&path).unwrap();
    let cached = config
        .observe_text_coverage_with_clock(|| at + TTL + Duration::from_millis(999))
        .unwrap();
    assert!(matches!(cached.age, CoverageAge::Cached(0)));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn valid_cached_path_executes_no_fresh_count_and_failed_refresh_not_cached() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "coverage-count-no-query.sqlite");
    seed(&path);
    let runtime = retained(&path);
    let first = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    let defaults = unconfigured();
    let config = runtime
        .observe_with_selected_coverage_defaults(&first, &defaults)
        .unwrap();
    let at = Instant::now();
    assert_eq!(
        config
            .observe_text_coverage_with_clock(|| at)
            .unwrap()
            .messages,
        2
    );
    // Remove only a disposable fixture table. A fresh COUNT would fail,
    // while actual auth/config metadata and a valid cached text fact remain.
    let db = Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE messages").unwrap();
    drop(db);
    let next = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 11.0)
        .unwrap();
    let config = runtime
        .observe_with_selected_coverage_defaults(&next, &defaults)
        .unwrap();
    let cached = config
        .observe_text_coverage_with_clock(|| at + Duration::from_secs(1))
        .unwrap();
    assert_eq!(cached.messages, 2);
    assert!(matches!(cached.age, CoverageAge::Cached(1)));
    assert!(config
        .observe_text_coverage_with_clock(|| at + TTL)
        .is_err());
    let (owned, _) = runtime.retained_pair();
    assert!(owned.search_text_coverage_cache.borrow().entries.is_empty());
}

#[test]
fn actual_config_fingerprint_key_and_retained_runtime_cache_are_separate() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "coverage-count-keys.sqlite");
    seed(&path);
    let runtime = retained(&path);
    let other = retained(&path);
    let first = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    let at = Instant::now();
    let absent = unconfigured();
    let configured_defaults = configured();
    let config = runtime
        .observe_with_selected_coverage_defaults(&first, &absent)
        .unwrap();
    assert_eq!(
        config
            .observe_text_coverage_with_clock(|| at)
            .unwrap()
            .messages,
        2
    );
    add_visible(&path);
    let next = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 11.0)
        .unwrap();
    let config = runtime
        .observe_with_selected_coverage_defaults(&next, &configured_defaults)
        .unwrap();
    let new_key = config
        .observe_text_coverage_with_clock(|| at + Duration::from_secs(1))
        .unwrap();
    assert_eq!(new_key.messages, 3);
    assert!(new_key.fingerprint.is_some());
    assert!(matches!(new_key.age, CoverageAge::Fresh));
    let old_key = runtime
        .observe_with_selected_coverage_defaults(&next, &absent)
        .unwrap();
    assert_eq!(
        old_key
            .observe_text_coverage_with_clock(|| at + Duration::from_secs(2))
            .unwrap()
            .messages,
        2
    );
    let foreign = other
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 11.0)
        .unwrap();
    let config = other
        .observe_with_selected_coverage_defaults(&foreign, &absent)
        .unwrap();
    let fresh = config
        .observe_text_coverage_with_clock(|| at + Duration::from_secs(2))
        .unwrap();
    assert_eq!(fresh.messages, 3);
    assert!(matches!(fresh.age, CoverageAge::Fresh));
    let (owned, _) = runtime.retained_pair();
    assert_eq!(owned.search_text_coverage_cache.borrow().entries.len(), 2);
    // Fresh miss purges expired keys globally, matching legacy TTL sweep.
    let config = runtime
        .observe_with_selected_coverage_defaults(&next, &absent)
        .unwrap();
    config
        .observe_text_coverage_with_clock(|| at + TTL + Duration::from_secs(1))
        .unwrap();
    assert_eq!(owned.search_text_coverage_cache.borrow().entries.len(), 1);
}

#[test]
fn changed_actual_owner_cannot_reuse_old_bound_cache_or_foreign_count() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "coverage-count-owner.sqlite");
    seed(&path);
    let runtime = retained(&path);
    let first = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    let defaults = unconfigured();
    let config = runtime
        .observe_with_selected_coverage_defaults(&first, &defaults)
        .unwrap();
    let at = Instant::now();
    assert_eq!(
        config
            .observe_text_coverage_with_clock(|| at)
            .unwrap()
            .messages,
        2
    );
    let db = Connection::open(&path).unwrap();
    db.execute(
        "UPDATE settings SET value='fictional-other-owner' WHERE key='service_owner_user_id'",
        [],
    )
    .unwrap();
    drop(db);
    assert!(config
        .observe_text_coverage_with_clock(|| at + Duration::from_secs(1))
        .is_err());
    let next = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 11.0)
        .unwrap();
    let config = runtime
        .observe_with_selected_coverage_defaults(&next, &defaults)
        .unwrap();
    let fresh = config
        .observe_text_coverage_with_clock(|| at + Duration::from_secs(1))
        .unwrap();
    assert_eq!(
        (fresh.owner, fresh.messages, fresh.conversations),
        ("fictional-other-owner", 1, 1)
    );
    assert!(matches!(fresh.age, CoverageAge::Fresh));
}

#[test]
fn actual_producer_uses_own_monotonic_clock_on_valid_retained_fixture() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "coverage-count-clock.sqlite");
    seed(&path);
    let runtime = retained(&path);
    let bound = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    let defaults = unconfigured();
    let config = runtime
        .observe_with_selected_coverage_defaults(&bound, &defaults)
        .unwrap();
    assert!(matches!(
        config.observe_text_coverage().unwrap().age,
        CoverageAge::Fresh
    ));
    assert!(matches!(
        config.observe_text_coverage().unwrap().age,
        CoverageAge::Cached(_)
    ));
}
