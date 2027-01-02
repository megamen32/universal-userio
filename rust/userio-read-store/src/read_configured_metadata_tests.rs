//! Actual private configured ordinary metadata proof on test-owned SQLite.
//! No process environment, provider, public listener or real credential.
use super::*;
use crate::auth_startup_config::{fictional_auth_startup, fictional_auth_startup_with_inbound};

const HEADER: [(&str, &str); 1] = [("authorization", "Bearer fictional-configured-reading")];
const READING_ROUTE: &str = "/v1/preferences/reading";
const AI_ROUTE: &str = "/v1/preferences/ai";
const CAPABILITIES_ROUTE: &str = "/v1/preferences/capabilities";
const SEND_ROUTE: &str = "/v1/preferences/send";
const CONTEXT_ROUTE: &str = "/v1/preferences/context";
const PRINCIPAL_ROUTE: &str = "/v1/connection-principal";

pub(in super::super::super) fn configured_fixture(fixture: &Fixture, name: &str) -> PathBuf {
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
             ('fictional-configured-owner','automatic_ai_paused','1',0),
             ('fictional-configured-owner','capability:read','0',0),
             ('fictional-configured-owner','capability:send','0',0),
             ('fictional-configured-owner','capability:download','1',0),
             ('fictional-other-owner','auto_read','true',0),
             ('fictional-other-owner','automatic_ai_paused','0',0),
             ('fictional-other-owner','capability:send','1',0);",
    )
}

#[test]
fn actual_configured_metadata_requires_verified_identity_and_keeps_read_disabled_metadata() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "configured-reading.sqlite");
    let before = fs::read(&path).unwrap();
    let selection = selected(path.to_str().unwrap(), None);
    let runtime =
        compose_read_runtime(&selection, Some(proof(&selection, &path, None, None))).unwrap();
    let policy = fictional_auth_startup("fictional-configured-reading", "").unwrap();

    let cases = [
        (READING_ROUTE, json!({"auto_read":false})),
        (AI_ROUTE, json!({"paused":true})),
        (
            CAPABILITIES_ROUTE,
            json!({"capabilities":{"read":false,"subscribe":true,"send":false,"download":true}}),
        ),
        (SEND_ROUTE, json!({"send_enabled":false})),
        (
            PRINCIPAL_ROUTE,
            json!({"user_id":"fictional-configured-owner","username":"fictional-owner","can_manage":false}),
        ),
    ];
    let unknown_inbound =
        fictional_auth_startup_with_inbound("fictional-configured-reading", Some("[{}]")).unwrap();
    for (route, expected) in cases {
        let ticket = runtime
            .verify_private_configured_metadata(&policy, "GET", route, &HEADER, 10.0)
            .unwrap();
        assert_eq!(
            runtime.serve_private_configured_metadata(ticket),
            NativeReadReply {
                status: 200,
                body: expected
            }
        );
        let with_query = format!("{route}?user_id=fictional-other-owner");
        let empty_query = format!("{route}?");
        for (method, raw_target) in [
            ("POST", route),
            ("GET", with_query.as_str()),
            ("GET", empty_query.as_str()),
        ] {
            let reply = runtime
                .verify_private_configured_metadata(&policy, method, raw_target, &HEADER, 10.0)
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
                .verify_private_configured_metadata(&policy, "GET", route, headers, 10.0)
                .err()
                .unwrap();
            assert_eq!(reply.status, 503);
        }
        assert_eq!(
            runtime
                .verify_private_configured_metadata(&policy, "GET", route, &HEADER, f64::NAN)
                .err()
                .unwrap()
                .status,
            503
        );
        assert_eq!(
            runtime
                .verify_private_configured_metadata(&unknown_inbound, "GET", route, &HEADER, 10.0)
                .err()
                .unwrap()
                .status,
            503
        );
    }
    for raw_target in [
        "/v1/preferences/reading/",
        "/v1/preferences/READING",
        "/v1/preferences/%72eading",
        "/v1/preferences/unknown",
        "/v1/workspace/events/",
        "/v1/conversations/",
        "/v1/conversations/same",
        "/v1/accounts/",
    ] {
        let reply = runtime
            .verify_private_configured_metadata(&policy, "GET", raw_target, &HEADER, 10.0)
            .err()
            .unwrap();
        assert_eq!(reply.status, 403);
    }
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
fn configured_metadata_proof_rechecks_identity_capabilities_and_exact_runtime() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "configured-reading-stale.sqlite");
    let selection = selected(path.to_str().unwrap(), None);
    let runtime =
        compose_read_runtime(&selection, Some(proof(&selection, &path, None, None))).unwrap();
    let other =
        compose_read_runtime(&selection, Some(proof(&selection, &path, None, None))).unwrap();
    let policy = fictional_auth_startup("fictional-configured-reading", "").unwrap();

    let ticket = runtime
        .verify_private_configured_metadata(&policy, "GET", AI_ROUTE, &HEADER, 10.0)
        .unwrap();
    assert_eq!(other.serve_private_configured_metadata(ticket).status, 403);

    let ticket = runtime
        .verify_private_configured_metadata(&policy, "GET", CAPABILITIES_ROUTE, &HEADER, 10.0)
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
    assert_eq!(
        runtime.serve_private_configured_metadata(ticket).status,
        503
    );
    assert_eq!(fs::read(&path).unwrap(), before);

    let ticket = runtime
        .verify_private_configured_metadata(&policy, "GET", SEND_ROUTE, &HEADER, 10.0)
        .unwrap();
    let mutation = Connection::open(&path).unwrap();
    mutation.execute(
        "UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'",
        [],
    ).unwrap();
    drop(mutation);
    let before = fs::read(&path).unwrap();
    assert_eq!(
        runtime.serve_private_configured_metadata(ticket).status,
        503
    );
    assert_eq!(fs::read(&path).unwrap(), before);

    let mutation = Connection::open(&path).unwrap();
    mutation
        .execute("DELETE FROM settings WHERE key='service_owner_user_id'", [])
        .unwrap();
    drop(mutation);
    let before = fs::read(&path).unwrap();
    assert_eq!(
        runtime
            .verify_private_configured_metadata(&policy, "GET", READING_ROUTE, &HEADER, 10.0)
            .err()
            .unwrap()
            .status,
        503
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
}

#[test]
fn configured_context_exact_private_route_labels_and_refusals() {
    use std::os::unix::ffi::OsStringExt;
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "configured-context.sqlite");
    let edit = Connection::open(&path).unwrap();
    edit.execute_batch(
        "INSERT INTO user_preferences VALUES
      ('fictional-configured-owner','context_message_count','9',0),
      ('fictional-other-owner','context_message_count','2',0);",
    )
    .unwrap();
    drop(edit);
    let select_labels = |invalid| {
        select_startup(|name| match name {
            DATABASE => Some(path.as_os_str().to_owned()),
            RELEASE => None,
            TEXT_MODEL => Some(if invalid {
                OsString::from_vec(vec![0xff])
            } else {
                OsString::from("  fictional-text  ")
            }),
            IMAGE_MODEL => Some(OsString::from("fictional-image")),
            _ => panic!("unexpected startup selector"),
        })
        .unwrap()
    };
    let selection = select_labels(false);
    let runtime =
        compose_read_runtime(&selection, Some(proof(&selection, &path, None, None))).unwrap();
    let unavailable_selection = select_labels(true);
    let unavailable_runtime = compose_read_runtime(
        &unavailable_selection,
        Some(proof(&unavailable_selection, &path, None, None)),
    )
    .unwrap();
    let policy = fictional_auth_startup("fictional-configured-reading", "").unwrap();
    let before = fs::read(&path).unwrap();
    let ticket = runtime
        .verify_private_configured_metadata(&policy, "GET", CONTEXT_ROUTE, &HEADER, 10.0)
        .unwrap();
    assert_eq!(
        runtime.serve_private_configured_metadata(ticket),
        NativeReadReply {
            status: 200,
            body: json!({"context":{
                "message_count":9,"max_message_count":150,"token_budget":1000,"max_token_budget":48000,
                "summary_token_budget":1200,"summary_retention_days":90,
                "cache_channels":{"telegram":true,"gmail":false,"whatsapp":false,"max":false,"sms":false,"chatgpt":false,"vk":false},
                "cache_conversation_kinds":{"direct":true,"group":false,"channel":false,"unknown":false},
                "models":{"text":"fictional-text","image":"fictional-image"}
            }})
        }
    );
    let ticket = unavailable_runtime
        .verify_private_configured_metadata(&policy, "GET", CONTEXT_ROUTE, &HEADER, 10.0)
        .unwrap();
    assert_eq!(
        unavailable_runtime
            .serve_private_configured_metadata(ticket)
            .status,
        503
    );
    for (method, route) in [
        ("POST", CONTEXT_ROUTE),
        ("GET", "/v1/preferences/context?"),
        ("GET", "/v1/preferences/context?owner=other"),
        ("GET", "/v1/preferences/context/"),
        ("GET", "/v1/preferences/%63ontext"),
    ] {
        assert_eq!(
            runtime
                .verify_private_configured_metadata(&policy, method, route, &HEADER, 10.0)
                .err()
                .unwrap()
                .status,
            403
        );
    }
    assert_eq!(
        runtime
            .verify_private_configured_metadata(
                &policy,
                "GET",
                CONTEXT_ROUTE,
                &[("authorization", "Bearer fictional-wrong")],
                10.0
            )
            .err()
            .unwrap()
            .status,
        503
    );
    let ticket = runtime
        .verify_private_configured_metadata(&policy, "GET", CONTEXT_ROUTE, &HEADER, 10.0)
        .unwrap();
    assert_eq!(
        unavailable_runtime
            .serve_private_configured_metadata(ticket)
            .status,
        403
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    let ticket = runtime
        .verify_private_configured_metadata(&policy, "GET", CONTEXT_ROUTE, &HEADER, 10.0)
        .unwrap();
    let edit = Connection::open(&path).unwrap();
    edit.execute("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'",[]).unwrap();
    drop(edit);
    assert_eq!(
        runtime.serve_private_configured_metadata(ticket).status,
        503
    );
    assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
}
#[cfg(feature = "raw-http-transport")]
#[test]
fn configured_raw_transport_keeps_exact_metadata_targets() {
    for target in [
        READING_ROUTE,
        AI_ROUTE,
        CAPABILITIES_ROUTE,
        SEND_ROUTE,
        CONTEXT_ROUTE,
        PRINCIPAL_ROUTE,
        "/v1/webhooks/incoming",
        "/v1/conversations",
        "/v1/conversations?source=telegram",
    ] {
        assert!(super::super::configured_metadata_target_supported(target));
    }
    for target in [
        "/v1/preferences/context?owner=other",
        "/v1/preferences/context?",
        "/v1/accounts/",
        "/v1/workspace/events/",
        "/v1/conversations/same",
        "/v1/%63onversations",
    ] {
        assert!(!super::super::configured_metadata_target_supported(target));
    }
}

#[test]
fn configured_principal_bound_receipt_never_displays_another_owner() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "configured-principal.sqlite");
    let selection = selected(path.to_str().unwrap(), None);
    let runtime =
        compose_read_runtime(&selection, Some(proof(&selection, &path, None, None))).unwrap();
    let policy = fictional_auth_startup("fictional-configured-reading", "").unwrap();
    let ticket = runtime
        .verify_private_configured_metadata(&policy, "GET", PRINCIPAL_ROUTE, &HEADER, 10.0)
        .unwrap();

    // Fictional store changes between verification and response. The
    // retained receipt must refuse, never switch to the new configured owner.
    let edit = Connection::open(&path).unwrap();
    edit.execute(
        "UPDATE settings SET value='fictional-other-owner' WHERE key='service_owner_user_id'",
        [],
    )
    .unwrap();
    drop(edit);
    let before = fs::read(&path).unwrap();
    assert_eq!(
        runtime.serve_private_configured_metadata(ticket).status,
        503
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn configured_webhook_receipt_refuses_changed_owner_before_projection() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "configured-webhook-owner.sqlite");
    let edit = Connection::open(&path).unwrap();
    edit.execute_batch(
        "CREATE TABLE user_webhook_settings(user_id TEXT PRIMARY KEY,enabled INTEGER,
           endpoint TEXT,secret_ref TEXT,include_message_text INTEGER,
           last_attempt_at REAL,last_success_at REAL,last_error TEXT);
         INSERT INTO user_webhook_settings VALUES
           ('fictional-other-owner',1,'https://fictional.invalid/foreign',
            'foreign-marker',0,NULL,NULL,'');",
    )
    .unwrap();
    drop(edit);
    let selection = selected(path.to_str().unwrap(), None);
    let runtime =
        compose_read_runtime(&selection, Some(proof(&selection, &path, None, None))).unwrap();
    let policy = fictional_auth_startup("fictional-configured-reading", "").unwrap();
    let target = "/v1/webhooks/incoming";
    let ticket = runtime
        .verify_private_configured_metadata(&policy, "GET", target, &HEADER, 10.0)
        .unwrap();

    let edit = Connection::open(&path).unwrap();
    edit.execute(
        "UPDATE settings SET value='fictional-other-owner' WHERE key='service_owner_user_id'",
        [],
    )
    .unwrap();
    drop(edit);
    let before = fs::read(&path).unwrap();
    let reply = runtime.serve_private_configured_metadata(ticket);
    assert_eq!(reply.status, 503);
    assert!(!reply.body.to_string().contains("foreign"));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn configured_conversation_bound_query_refuses_stale_read_or_owner() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "configured-conversation-query.sqlite");
    let selection = selected(path.to_str().unwrap(), None);
    let runtime =
        compose_read_runtime(&selection, Some(proof(&selection, &path, None, None))).unwrap();
    let policy = fictional_auth_startup("fictional-configured-reading", "").unwrap();
    let target = "/v1/conversations?source=telegram&conversation_ids=same";
    let stale = runtime
        .verify_private_configured_metadata(&policy, "GET", target, &HEADER, 10.0)
        .unwrap();
    // A read-disabled ticket cannot turn into a read grant when the retained
    // preference changes after verification.
    let edit = Connection::open(&path).unwrap();
    edit.execute(
        "UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'",
        [],
    )
    .unwrap();
    drop(edit);
    let before = fs::read(&path).unwrap();
    assert_eq!(runtime.serve_private_configured_metadata(stale).status, 503);
    assert_eq!(fs::read(&path).unwrap(), before);

    let stale = runtime
        .verify_private_configured_metadata(&policy, "GET", target, &HEADER, 10.0)
        .unwrap();
    let edit = Connection::open(&path).unwrap();
    edit.execute(
        "UPDATE settings SET value='fictional-other-owner' WHERE key='service_owner_user_id'",
        [],
    )
    .unwrap();
    drop(edit);
    let before = fs::read(&path).unwrap();
    assert_eq!(runtime.serve_private_configured_metadata(stale).status, 503);
    assert_eq!(fs::read(&path).unwrap(), before);
}
