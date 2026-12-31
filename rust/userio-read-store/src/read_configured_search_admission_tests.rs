//! Synthetic retained runtime/credential fixtures. No live query, actual
//! credentials, provider, transport or public activation.
use super::super::{
    compose_process_read_runtime,
    tests::{configured_metadata::configured_fixture, Fixture},
};
use super::*;
use crate::{
    auth_startup_config::{fictional_auth_startup, fictional_auth_startup_with_inbound},
    read_process_startup::select_startup,
    read_startup_config::ReadDependencyState,
};
use rusqlite::Connection;
use std::{fs, path::Path};

const HEADERS: [(&str, &str); 1] = [("authorization", "Bearer fictional-configured-search")];
const ROUTE: &str = "/v1/search?q=fixture&scope=message&mode=text&match_type=exact";

fn opened(path: &Path) -> NativeReadRuntimeHandle {
    let selection = select_startup(|name| match name {
        "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
        "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
        _ => panic!("unexpected fictional selector"),
    })
    .unwrap();
    compose_process_read_runtime(&selection).unwrap()
}

fn enable_supported_fixture(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read';
        UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:download';").unwrap();
}

#[test]
fn actual_configured_search_only_binds_exact_retained_owner_and_ordered_query() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "configured-search.sqlite");
    enable_supported_fixture(&path);
    let before = fs::read(&path).unwrap();
    let runtime = opened(&path);
    let policy = fictional_auth_startup("fictional-configured-search", "").unwrap();
    let route = format!("{ROUTE}&q=ignored-second&user_id=fictional-other-owner");
    let proof = runtime
        .verify_private_configured_search(&policy, "GET", &route, &HEADERS, 10.0)
        .unwrap();
    runtime.recheck_private_configured_search(&proof).unwrap();
    let observed = configured_only(&proof.inner)
        .unwrap()
        .current_identity(runtime.service().store())
        .unwrap();
    assert_eq!(observed.user_id(), "fictional-configured-owner");
    assert_eq!(
        proof.parsed.query_pairs().last(),
        Some(&("user_id", "fictional-other-owner"))
    );
    // The ordinary configured metadata receiver now also admits the exact
    // reviewed search route, with the same credentials/capability evidence.
    assert!(runtime
        .verify_private_configured_metadata(&policy, "GET", &route, &HEADERS, 10.0)
        .is_ok());
    for (method, invalid) in [("POST", ROUTE), ("GET", "/v1/search/not-supported")] {
        assert_eq!(runtime.verify_private_configured_metadata(&policy, method, invalid, &HEADERS, 10.0)
            .err().unwrap().status, 403);
    }
    assert_eq!(runtime.verify_private_configured_metadata(&policy, "GET", ROUTE, &[], 10.0)
        .err().unwrap().status, 503);
    assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
    assert!(runtime
        .service()
        .store()
        .connection
        .is_readonly("main")
        .unwrap());
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn missing_foreign_and_unproved_inbound_credentials_refuse() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "configured-search-missing.sqlite");
    enable_supported_fixture(&path);
    let runtime = opened(&path);
    let before = fs::read(&path).unwrap();
    let policy = fictional_auth_startup("fictional-configured-search", "").unwrap();
    for headers in [
        &[][..],
        &[("authorization", "Bearer fictional-wrong")][..],
        &[HEADERS[0], ("authorization", "Bearer fictional-other")][..],
    ] {
        assert_eq!(
            runtime
                .verify_private_configured_search(&policy, "GET", ROUTE, headers, 10.0)
                .err()
                .unwrap()
                .status,
            503
        );
    }
    let unknown =
        fictional_auth_startup_with_inbound("fictional-configured-search", Some("[{}]")).unwrap();
    assert_eq!(
        runtime
            .verify_private_configured_search(&unknown, "GET", ROUTE, &HEADERS, 10.0)
            .err()
            .unwrap()
            .status,
        503
    );
    assert_eq!(
        runtime
            .verify_private_configured_search(&policy, "GET", ROUTE, &HEADERS, f64::NAN)
            .err()
            .unwrap()
            .status,
        503
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn exact_route_and_capability_order_and_unsupported_slice() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "configured-search-scope.sqlite");
    let runtime = opened(&path);
    let policy = fictional_auth_startup("fictional-configured-search", "").unwrap();
    // Read-disabled legacy response precedes malformed query validation.
    let refusal = runtime
        .verify_private_configured_search(
            &policy,
            "GET",
            "/v1/search?match_type=invalid",
            &HEADERS,
            10.0,
        )
        .err()
        .unwrap();
    assert_eq!(refusal.status, 403);
    assert_eq!(refusal.body, json!({"error":"read_capability_disabled"}));
    enable_supported_fixture(&path);
    for (method, target) in [
        ("POST", ROUTE),
        ("GET", "/v1/search/"),
        ("GET", "/v1/%73earch"),
        ("GET", "/v1/search/settings"),
    ] {
        assert_eq!(
            runtime
                .verify_private_configured_search(&policy, method, target, &HEADERS, 10.0)
                .err()
                .unwrap()
                .status,
            403
        );
    }
    let invalid = runtime
        .verify_private_configured_search(
            &policy,
            "GET",
            "/v1/search?scope=message&mode=text&match_type=invalid",
            &HEADERS,
            10.0,
        )
        .err()
        .unwrap();
    assert_eq!(invalid.status, 400);
    let unavailable = runtime
        .verify_private_configured_search(
            &policy,
            "GET",
            "/v1/search?scope=conversation&match_type=exact",
            &HEADERS,
            10.0,
        )
        .err()
        .unwrap();
    assert_eq!(unavailable.status, 503);
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:download'",[]).unwrap();
    drop(db);
    let refusal = runtime
        .verify_private_configured_search(&policy, "GET", ROUTE, &HEADERS, 10.0)
        .err()
        .unwrap();
    assert_eq!(refusal.status, 503);
    assert_eq!(
        refusal.body,
        json!({"error":"attachment search unavailable"})
    );
}

#[test]
fn same_runtime_and_immutable_query_and_fresh_identity_capabilities_required() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "configured-search-stale.sqlite");
    enable_supported_fixture(&path);
    let runtime = opened(&path);
    let foreign = opened(&path);
    let policy = fictional_auth_startup("fictional-configured-search", "").unwrap();
    let proof = runtime
        .verify_private_configured_search(&policy, "GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    assert_eq!(
        foreign
            .recheck_private_configured_search(&proof)
            .err()
            .unwrap()
            .status,
        403
    );
    let mut tampered = runtime
        .verify_private_configured_search(&policy, "GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    tampered
        .parsed
        .decoded_query
        .push(("q".into(), "foreign".into()));
    assert_eq!(
        runtime
            .recheck_private_configured_search(&tampered)
            .err()
            .unwrap()
            .status,
        403
    );
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:read'",[]).unwrap();
    drop(db);
    assert_eq!(
        runtime
            .recheck_private_configured_search(&proof)
            .err()
            .unwrap()
            .status,
        503
    );
    enable_supported_fixture(&path);
    let proof = runtime
        .verify_private_configured_search(&policy, "GET", ROUTE, &HEADERS, 10.0)
        .unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute(
        "UPDATE users SET username='fictional-renamed' WHERE id='fictional-configured-owner'",
        [],
    )
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    assert_eq!(
        runtime
            .recheck_private_configured_search(&proof)
            .err()
            .unwrap()
            .status,
        503
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn actual_retained_pair_search_refuses_missing_configuration_and_wrong_route() {
    use crate::read_process_startup::combined_selection::fictional_pair;
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "retained-search.sqlite");
    enable_supported_fixture(&path);
    let retained = |name: &str| {
        let read = select_startup(|key| match key {
            "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
            "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
            _ => panic!("unexpected fictional selector"),
        })
        .unwrap();
        fictional_pair(read, fictional_auth_startup(name, "").unwrap())
            .unwrap()
            .open_combined_read_runtime()
            .unwrap()
    };
    let before = fs::read(&path).unwrap();
    let runtime = retained("fictional-configured-search");
    let foreign = retained("fictional-other-search");
    let bound = runtime
        .verify_private_retained_search("GET", ROUTE, &HEADERS)
        .unwrap();
    runtime.recheck_private_retained_search(&bound).unwrap();
    assert_eq!(
        foreign
            .recheck_private_retained_search(&bound)
            .err()
            .unwrap()
            .status,
        403
    );
    // This fixture never installed the actual search settings schema. The
    // now-supported route must fail closed instead of inventing coverage.
    let db = Connection::open(&path).unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM sqlite_master WHERE name='user_search_settings'",
        [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    drop(db);
    assert_eq!(runtime.serve_private_configured_request("GET", ROUTE, &HEADERS),
        NativeReadReply { status: 503, body: json!({"error":"read service unavailable"}) });
    assert_eq!(runtime.serve_private_configured_request("POST", ROUTE, &HEADERS).status,403);
    assert_eq!(runtime.serve_private_configured_request("GET", "/v1/search/not-supported", &HEADERS).status,403);
    assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
    assert_eq!(fs::read(&path).unwrap(), before);
}
