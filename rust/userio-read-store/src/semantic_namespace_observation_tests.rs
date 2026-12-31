use super::super::super::super::tests::{configured_metadata::configured_fixture, Fixture};
use super::super::{select_defaults, PrivateCombinedReadRuntime, SelectedCoverageDefaults};
use super::*;
use crate::{
    auth_startup_config::fictional_auth_startup,
    read_process_startup::{combined_selection::fictional_pair, select_startup},
};
use std::{fs, path::Path};

const NAMESPACE_DDL:&str="CREATE TABLE search_vector_namespace_v2 (
    user_id TEXT NOT NULL,fingerprint TEXT NOT NULL,collection TEXT NOT NULL,
    checkpoint INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(user_id,fingerprint),UNIQUE(user_id,collection));";
const META_DDL:&str="CREATE TABLE search_vector_meta(name TEXT PRIMARY KEY,value TEXT NOT NULL,updated_at REAL NOT NULL);";
const OWNER: &str = "fictional-owner";

fn fp(ch: char) -> String {
    std::iter::repeat(ch).take(32).collect()
}
fn current() -> ConfiguredCoverageIdentity {
    ConfiguredCoverageIdentity {
        fingerprint: fp('a'),
        collection: "fixture-current".into(),
    }
}
fn fixture(meta: bool) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(NAMESPACE_DDL).unwrap();
    if meta {
        db.execute_batch(META_DDL).unwrap();
    }
    db
}
fn insert(db: &Connection, owner: &str, fingerprint: &str, collection: &str) {
    db.execute(
        "INSERT INTO search_vector_namespace_v2(user_id,fingerprint,collection) VALUES(?1,?2,?3)",
        (owner, fingerprint, collection),
    )
    .unwrap();
}
fn legacy(db: &Connection, owner: &str, fingerprint: &str) {
    db.execute(
        "INSERT INTO search_vector_meta(name,value,updated_at) VALUES(?1,?2,0)",
        (format!("fingerprint:{owner}"), fingerprint),
    )
    .unwrap();
}

#[test]
fn registered_exact_reuses_even_at_limit_without_reading_legacy_metadata() {
    let db = fixture(false);
    let id = current();
    insert(&db, OWNER, &id.fingerprint, &id.collection);
    for (fingerprint, collection) in [('b', "fixture-b"), ('c', "fixture-c"), ('d', "fixture-d")] {
        insert(&db, OWNER, &fp(fingerprint), collection);
    }
    assert_eq!(
        observe_snapshot(&db, OWNER, &id),
        Ok(ObservedOrigin::RegisteredV2)
    );
    // Same collection/different identity refuses before any legacy read.
    let conflict = ConfiguredCoverageIdentity {
        fingerprint: fp('e'),
        collection: id.collection,
    };
    assert_eq!(
        observe_snapshot(&db, OWNER, &conflict),
        Err(NamespaceObservationError::CollectionConflict)
    );
}

#[test]
fn exact_legacy_identity_is_distinct_and_reserved_slot_and_max4_are_enforced() {
    let db = fixture(true);
    let id = current();
    legacy(&db, OWNER, &id.fingerprint);
    assert_eq!(
        observe_snapshot(&db, OWNER, &id),
        Ok(ObservedOrigin::LegacyFingerprintOnly)
    );
    for (fingerprint, collection) in [('b', "fixture-b"), ('c', "fixture-c"), ('d', "fixture-d")] {
        insert(&db, OWNER, &fp(fingerprint), collection);
    }
    assert_eq!(
        observe_snapshot(&db, OWNER, &id),
        Ok(ObservedOrigin::LegacyFingerprintOnly)
    );
    // A different unregistered legacy identity reserves the fourth slot.
    db.execute(
        "UPDATE search_vector_meta SET value=?1 WHERE name=?2",
        (fp('e'), format!("fingerprint:{OWNER}")),
    )
    .unwrap();
    assert_eq!(
        observe_snapshot(&db, OWNER, &id),
        Err(NamespaceObservationError::NamespaceLimit)
    );
    // With legacy already registered, the reserved slot is no longer
    // subtracted; missing current registration remains unverified.
    db.execute(
        "UPDATE search_vector_meta SET value=?1 WHERE name=?2",
        (fp('b'), format!("fingerprint:{OWNER}")),
    )
    .unwrap();
    assert_eq!(
        observe_snapshot(&db, OWNER, &id),
        Err(NamespaceObservationError::Unverified)
    );
    insert(&db, OWNER, &fp('e'), "fixture-e");
    assert_eq!(
        observe_snapshot(&db, OWNER, &id),
        Err(NamespaceObservationError::NamespaceLimit)
    );
}

#[test]
fn foreign_metadata_never_supplies_registration_and_incoherent_same_fingerprint_refused() {
    let db = fixture(true);
    let id = current();
    insert(&db, "fictional-foreign", &id.fingerprint, &id.collection);
    legacy(&db, "fictional-foreign", &id.fingerprint);
    assert_eq!(
        observe_snapshot(&db, OWNER, &id),
        Err(NamespaceObservationError::Unverified)
    );
    insert(
        &db,
        OWNER,
        &id.fingerprint,
        "different-fictional-collection",
    );
    assert_eq!(
        observe_snapshot(&db, OWNER, &id),
        Err(NamespaceObservationError::MalformedIdentity)
    );
}

#[test]
fn malformed_legacy_and_duplicate_registration_fail_closed() {
    let db = fixture(true);
    let id = current();
    legacy(&db, OWNER, "malformed-fictional-fingerprint");
    assert_eq!(
        observe_snapshot(&db, OWNER, &id),
        Err(NamespaceObservationError::MalformedIdentity)
    );
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE search_vector_namespace_v2(user_id TEXT,fingerprint TEXT,collection TEXT);",
    )
    .unwrap();
    insert(&db, OWNER, &id.fingerprint, &id.collection);
    insert(&db, OWNER, &id.fingerprint, &id.collection);
    assert_eq!(
        observe_snapshot(&db, OWNER, &id),
        Err(NamespaceObservationError::MalformedIdentity)
    );
}

const ROUTE: &str = "/v1/search?q=fixture&scope=message&mode=text&match_type=exact";
const HEADERS: [(&str, &str); 1] = [("authorization", "Bearer fictional-namespace")];

fn retained(path: &Path) -> PrivateCombinedReadRuntime {
    let read = select_startup(|name| match name {
        "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
        "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
        _ => panic!("unexpected fictional selector"),
    })
    .unwrap();
    fictional_pair(
        read,
        fictional_auth_startup("fictional-namespace", "").unwrap(),
    )
    .unwrap()
    .open_combined_read_runtime()
    .unwrap()
}

fn selected() -> SelectedCoverageDefaults {
    select_defaults(|name| match name {
        "USERIO_SEARCH_QDRANT_URL" => Some("fixture-q".into()),
        "USERIO_SEARCH_QDRANT_COLLECTION" => Some("fixture-collection".into()),
        "USERIO_SEARCH_EMBEDDING_URL" => Some("fixture-e".into()),
        "USERIO_SEARCH_EMBEDDING_MODEL" => Some("fixture-m".into()),
        _ => None,
    })
    .unwrap()
}

#[test]
fn actual_retained_configuration_namespace_observation_rechecks_and_never_grants() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "semantic-namespace.sqlite");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read';
        UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:download';
        CREATE TABLE IF NOT EXISTS user_search_settings (
            user_id TEXT PRIMARY KEY,qdrant_url TEXT NOT NULL DEFAULT '',qdrant_collection TEXT NOT NULL DEFAULT '',
            embedding_url TEXT NOT NULL DEFAULT '',embedding_model TEXT NOT NULL DEFAULT '',dimensions INTEGER NOT NULL DEFAULT 2048);").unwrap();
    db.execute_batch(NAMESPACE_DDL).unwrap();
    db.execute_batch(META_DDL).unwrap();
    drop(db);
    let runtime = retained(&path);
    let bound = runtime
        .verify_private_retained_search_at("GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    let empty = select_defaults(|_| None).unwrap();
    let config = runtime
        .observe_with_selected_coverage_defaults(&bound, &empty)
        .unwrap();
    assert!(matches!(
        config.observe_semantic_namespace(),
        Err(NamespaceObservationError::NotConfigured)
    ));
    let defaults = selected();
    let config = runtime
        .observe_with_selected_coverage_defaults(&bound, &defaults)
        .unwrap();
    let id = config.identity.as_ref().unwrap();
    let db = Connection::open(&path).unwrap();
    insert(
        &db,
        "fictional-other-owner",
        &id.fingerprint,
        &id.collection,
    );
    drop(db);
    assert!(matches!(
        config.observe_semantic_namespace(),
        Err(NamespaceObservationError::Unverified)
    ));
    let db = Connection::open(&path).unwrap();
    insert(
        &db,
        "fictional-configured-owner",
        &id.fingerprint,
        &id.collection,
    );
    drop(db);
    let before = fs::read(&path).unwrap();
    let observed = config.observe_semantic_namespace().unwrap();
    assert_eq!(observed.origin, ObservedOrigin::RegisteredV2);
    observed.recheck().unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = Connection::open(&path).unwrap();
    db.execute(
        "DELETE FROM search_vector_namespace_v2 WHERE user_id='fictional-configured-owner'",
        [],
    )
    .unwrap();
    legacy(&db, "fictional-configured-owner", &id.fingerprint);
    drop(db);
    assert_eq!(observed.recheck(), Err(NamespaceObservationError::Changed));
    let legacy_observation = config.observe_semantic_namespace().unwrap();
    assert_eq!(
        legacy_observation.origin,
        ObservedOrigin::LegacyFingerprintOnly
    );
}
