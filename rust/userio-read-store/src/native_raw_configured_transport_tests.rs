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
fn raw_header_to_actual_verified_five_metadata_routes_and_no_others() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let before = fs::read(&path).unwrap();
    let good = format!("Authorization: {AUTH}\r\n");
    for target in [
        "/v1/preferences/reading",
        "/v1/preferences/ai",
        "/v1/preferences/capabilities",
        "/v1/preferences/send",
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
