//! Actual private configured ordinary metadata proof on test-owned SQLite.
//! No process environment, provider, public listener or real credential.
use super::*;
use crate::auth_startup_config::{fictional_auth_startup, fictional_auth_startup_with_inbound};

const HEADER: [(&str, &str); 1] = [("authorization", "Bearer fictional-configured-reading")];
const ROUTE: &str = "/v1/preferences/reading";

fn configured_fixture(fixture: &Fixture, name: &str) -> PathBuf {
    fixture.schema_database(
        name,
        "CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
         CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
             revoked_at REAL, kind TEXT NOT NULL, token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
         CREATE TABLE oauth_sessions(session_hash BLOB PRIMARY KEY,user_id TEXT NOT NULL,expires_at REAL NOT NULL);
         INSERT INTO users VALUES('fictional-configured-owner','fictional-owner','owner'),
                                 ('fictional-other-owner','fictional-other','owner');
         INSERT INTO settings VALUES('service_owner_user_id','fictional-configured-owner');
         INSERT INTO user_preferences VALUES
             ('fictional-configured-owner','auto_read','false',0),
             ('fictional-configured-owner','capability:read','0',0),
             ('fictional-configured-owner','capability:send','0',0),
             ('fictional-configured-owner','capability:download','1',0),
             ('fictional-other-owner','auto_read','true',0);",
    )
}

#[test]
fn actual_configured_reading_requires_verified_identity_and_keeps_read_disabled_metadata() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "configured-reading.sqlite");
    let before = fs::read(&path).unwrap();
    let selection = selected(path.to_str().unwrap(), None);
    let runtime =
        compose_read_runtime(&selection, Some(proof(&selection, &path, None, None))).unwrap();
    let policy = fictional_auth_startup("fictional-configured-reading", "").unwrap();

    let ticket = runtime
        .verify_private_configured_reading(&policy, "GET", ROUTE, &HEADER, 10.0)
        .unwrap();
    assert_eq!(
        runtime.serve_private_configured_reading(ticket),
        NativeReadReply {
            status: 200,
            body: json!({"auto_read":false})
        }
    );

    for (method, raw_target) in [
        ("POST", ROUTE),
        ("GET", "/v1/preferences/send"),
        (
            "GET",
            "/v1/preferences/reading?user_id=fictional-other-owner",
        ),
        ("GET", "/v1/preferences/reading?"),
    ] {
        let reply = runtime
            .verify_private_configured_reading(&policy, method, raw_target, &HEADER, 10.0)
            .err()
            .unwrap();
        assert_eq!(reply.status, 403);
    }
    for headers in [
        &[][..],
        &[("authorization", "Bearer fictional-wrong")][..],
        &[HEADER[0], ("authorization", "Bearer fictional-other")][..],
    ] {
        let reply = runtime
            .verify_private_configured_reading(&policy, "GET", ROUTE, headers, 10.0)
            .err()
            .unwrap();
        assert_eq!(reply.status, 503);
    }
    let unknown_inbound =
        fictional_auth_startup_with_inbound("fictional-configured-reading", Some("[{}]")).unwrap();
    assert_eq!(
        runtime
            .verify_private_configured_reading(&unknown_inbound, "GET", ROUTE, &HEADER, 10.0)
            .err()
            .unwrap()
            .status,
        503
    );
    assert!(
        fictional_auth_startup_with_inbound("fictional-configured-reading", Some("{")).is_err()
    );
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
fn configured_reading_proof_rechecks_identity_capabilities_and_exact_runtime() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "configured-reading-stale.sqlite");
    let selection = selected(path.to_str().unwrap(), None);
    let runtime =
        compose_read_runtime(&selection, Some(proof(&selection, &path, None, None))).unwrap();
    let other =
        compose_read_runtime(&selection, Some(proof(&selection, &path, None, None))).unwrap();
    let policy = fictional_auth_startup("fictional-configured-reading", "").unwrap();

    let ticket = runtime
        .verify_private_configured_reading(&policy, "GET", ROUTE, &HEADER, 10.0)
        .unwrap();
    assert_eq!(other.serve_private_configured_reading(ticket).status, 403);

    let ticket = runtime
        .verify_private_configured_reading(&policy, "GET", ROUTE, &HEADER, 10.0)
        .unwrap();
    // Separate connection modifies only the disposable fixture, to exercise
    // real same-store stale-observation refusal without any live database.
    let mutation = Connection::open(&path).unwrap();
    mutation
        .execute(
            "UPDATE users SET username='fictional-renamed' WHERE id='fictional-configured-owner'",
            [],
        )
        .unwrap();
    drop(mutation);
    let before = fs::read(&path).unwrap();
    assert_eq!(runtime.serve_private_configured_reading(ticket).status, 503);
    assert_eq!(fs::read(&path).unwrap(), before);

    let ticket = runtime
        .verify_private_configured_reading(&policy, "GET", ROUTE, &HEADER, 10.0)
        .unwrap();
    let mutation = Connection::open(&path).unwrap();
    mutation.execute(
        "UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'",
        [],
    ).unwrap();
    drop(mutation);
    let before = fs::read(&path).unwrap();
    assert_eq!(runtime.serve_private_configured_reading(ticket).status, 503);
    assert_eq!(fs::read(&path).unwrap(), before);

    let mutation = Connection::open(&path).unwrap();
    mutation
        .execute("DELETE FROM settings WHERE key='service_owner_user_id'", [])
        .unwrap();
    drop(mutation);
    let before = fs::read(&path).unwrap();
    assert_eq!(
        runtime
            .verify_private_configured_reading(&policy, "GET", ROUTE, &HEADER, 10.0)
            .err()
            .unwrap()
            .status,
        503
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
}
