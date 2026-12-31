use super::*;
use crate::{
    auth_startup_config::fictional_auth_startup,
    read_process_startup::{
        combined_selection::fictional_pair,
        select_startup,
        trusted_composition::tests::{configured_metadata::configured_fixture, Fixture},
    },
};
use std::fs;

const HOST: &str = "127.0.0.1:8123";
const AUTH: &str = "Bearer fictional-native-raw";
fn fixture(fixture: &Fixture) -> (NativeConfiguredMetadataTransport, std::path::PathBuf) {
    let path = configured_fixture(fixture, "native-raw-transport.sqlite");
    let read = select_startup(|name| match name {
        "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
        "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
        _ => panic!("unexpected fictional selector"),
    })
    .unwrap();
    let auth = fictional_auth_startup("fictional-native-raw", "").unwrap();
    let runtime = fictional_pair(read, auth)
        .unwrap()
        .open_combined_read_runtime()
        .unwrap();
    (NativeConfiguredMetadataTransport { runtime }, path)
}

fn request<'a>(
    transport: &'a NativeConfiguredMetadataTransport,
    method: &str,
    target: &str,
    headers: &str,
) -> Result<NativeConfiguredRequest<'a>, NativeReadReply> {
    let raw = format!("{method} {target} HTTP/1.1\r\nHost: {HOST}\r\n{headers}\r\n");
    let head =
        raw_http_head::parse_fixture_head(raw.into_bytes(), HOST).map_err(receive_refusal)?;
    Ok(NativeConfiguredRequest { transport, head })
}

#[test]
fn raw_header_to_actual_verified_six_metadata_routes_and_no_others() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let before = fs::read(&path).unwrap();
    let good = format!("Authorization: {AUTH}\r\n");
    for target in [
        "/v1/preferences/reading",
        "/v1/preferences/ai",
        "/v1/preferences/capabilities",
        "/v1/preferences/send",
        "/v1/preferences/context",
        "/v1/connection-principal",
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        assert_eq!(transport.serve_received(req).unwrap().status, 200);
    }
    for target in [
        "/healthz",
        "/readyz",
        "/v1/accounts",
        "/v1/workspace/events",
        "/v1/search",
        "/v1/preferences/reading?",
        "/v1/preferences/%72eading",
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        assert!(transport.serve_received(req).is_none());
    }
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn trailing_auth_bytes_duplicate_body_and_foreign_receipt_fail_closed() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let other_fixture = Fixture::new();
    let (other, _) = fixture(&other_fixture);
    let before = fs::read(&path).unwrap();
    let target = "/v1/preferences/reading";
    for headers in [
        format!("Authorization: {AUTH} \r\n"),
        format!("Authorization: {AUTH}\t\r\n"),
        format!("Authorization: {AUTH}  \r\n"),
        "Authorization: Bearer fictional-other\r\n".to_string(),
        "".to_string(),
    ] {
        let req = request(&transport, "GET", target, &headers).unwrap();
        assert_eq!(transport.serve_received(req).unwrap().status, 503);
    }
    let duplicate = format!("Authorization: {AUTH}\r\nauthorization: Bearer other\r\n");
    assert_eq!(
        request(&transport, "GET", target, &duplicate)
            .err()
            .unwrap()
            .status,
        503
    );
    let body = format!("Authorization: {AUTH}\r\nContent-Length: 1\r\n");
    assert_eq!(
        request(&transport, "GET", target, &body)
            .err()
            .unwrap()
            .status,
        403
    );
    let good = format!("Authorization: {AUTH}\r\n");
    let method = request(&transport, "POST", target, &good).unwrap();
    assert_eq!(transport.serve_received(method).unwrap().status, 403);
    let foreign = request(&transport, "GET", target, &good).unwrap();
    assert_eq!(other.serve_received(foreign).unwrap().status, 403);
    drop(other);
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn configured_bearer_self_route_reports_exact_identity_not_manage_authority() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let other_f = Fixture::new();
    let (other, _) = fixture(&other_f);
    let target = "/v1/connection-principal";
    let good = format!("Authorization: {AUTH}\r\n");
    let expected = json!({
        "user_id": "fictional-configured-owner",
        "username": "fictional-owner",
        "can_manage": false
    });
    let before = fs::read(&path).unwrap();
    let req = request(&transport, "GET", target, &good).unwrap();
    let reply = transport.serve_received(req).unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, expected);

    for headers in ["Authorization: Bearer fictional-unrelated\r\n", ""] {
        let req = request(&transport, "GET", target, headers).unwrap();
        assert_eq!(transport.serve_received(req).unwrap().status, 503);
    }
    let req = request(&transport, "POST", target, &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 403);
    let req = request(&transport, "GET", target, &good).unwrap();
    assert_eq!(other.serve_received(req).unwrap().status, 403);
    for route in [
        "/v1/connection-principal?owner=fictional-other-owner",
        "/v1/connection-principal?",
        "/v1/connection-principal/",
        "/v1/%63onnection-principal",
    ] {
        let req = request(&transport, "GET", route, &good).unwrap();
        assert!(transport.serve_received(req).is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);

    // Legacy configured owner is always a service account, including when
    // read is enabled. Confirm this independently of the read preference.
    let edit = rusqlite::Connection::open(&path).unwrap();
    edit.execute(
        "UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'",
        [],
    )
    .unwrap();
    drop(edit);
    let before = fs::read(&path).unwrap();
    let req = request(&transport, "GET", target, &good).unwrap();
    let reply = transport.serve_received(req).unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, expected);
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn raw_context_route_owns_legacy_context_and_retained_model_labels() {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let f = Fixture::new();
    let path = configured_fixture(&f, "raw-context.sqlite");
    let edit = rusqlite::Connection::open(&path).unwrap();
    edit.execute_batch(
        "INSERT INTO user_preferences VALUES
         ('fictional-configured-owner','context_message_count','9',0),
         ('fictional-other-owner','context_message_count','2',0);",
    )
    .unwrap();
    drop(edit);

    let open = |invalid| {
        let read = select_startup(|name| match name {
            "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
            "USERIO_RELEASE_FILE" => None,
            "USERIO_AI_MODEL" => Some(if invalid {
                OsString::from_vec(vec![0xff])
            } else {
                OsString::from("  fictional-text  ")
            }),
            "USERIO_AI_IMAGE_MODEL" => Some(OsString::from("fictional-image")),
            _ => panic!("unexpected fictional selector"),
        })
        .unwrap();
        let auth = fictional_auth_startup("fictional-native-raw", "").unwrap();
        let runtime = fictional_pair(read, auth)
            .unwrap()
            .open_combined_read_runtime()
            .unwrap();
        NativeConfiguredMetadataTransport { runtime }
    };
    let transport = open(false);
    let unavailable = open(true);
    let before = fs::read(&path).unwrap();
    let target = "/v1/preferences/context";
    let good = format!("Authorization: {AUTH}\r\n");

    // Same exact own-context body as legacy; the fixture's read capability
    // is false, and the foreign owner's context count is different.
    let req = request(&transport, "GET", target, &good).unwrap();
    let reply = transport.serve_received(req).unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body,
        json!({"context":{
            "message_count":9,"max_message_count":150,"token_budget":1000,"max_token_budget":48000,
            "summary_token_budget":1200,"summary_retention_days":90,
            "cache_channels":{"telegram":true,"gmail":false,"whatsapp":false,"max":false,"sms":false,"chatgpt":false,"vk":false},
            "cache_conversation_kinds":{"direct":true,"group":false,"channel":false,"unknown":false},
            "models":{"text":"fictional-text","image":"fictional-image"}
        }})
    );

    let req = request(&unavailable, "GET", target, &good).unwrap();
    assert_eq!(unavailable.serve_received(req).unwrap().status, 503);
    for headers in ["Authorization: Bearer fictional-other\r\n", ""] {
        let req = request(&transport, "GET", target, headers).unwrap();
        assert_eq!(transport.serve_received(req).unwrap().status, 503);
    }
    let req = request(&transport, "POST", target, &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 403);
    let req = request(&transport, "GET", target, &good).unwrap();
    assert_eq!(unavailable.serve_received(req).unwrap().status, 403);
    for alias in [
        "/v1/preferences/context?owner=fictional-other-owner",
        "/v1/preferences/context?",
        "/v1/preferences/context/",
        "/v1/preferences/%63ontext",
    ] {
        let req = request(&transport, "GET", alias, &good).unwrap();
        assert!(transport.serve_received(req).is_none());
    }
    drop(transport);
    drop(unavailable);
    assert_eq!(fs::read(&path).unwrap(), before);
}
