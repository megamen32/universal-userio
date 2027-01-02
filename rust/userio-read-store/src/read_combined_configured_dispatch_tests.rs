use super::*;
use crate::{
    auth_startup_config::fictional_auth_startup,
    read_process_startup::{
        combined_selection::fictional_pair,
        select_startup,
        trusted_composition::tests::{configured_metadata::configured_fixture, Fixture},
    },
    read_startup_config::ReadDependencyState,
};
use serde_json::json;
use std::{fs, path::Path};

const HEADERS: [(&str, &str); 1] = [("authorization", "Bearer fictional-combined-dispatch")];

fn opened(path: &Path, service: &str) -> PrivateCombinedReadRuntime {
    let read = select_startup(|name| match name {
        "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
        "USERIO_RELEASE_FILE" | "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
        _ => panic!("unexpected fictional selector"),
    })
    .unwrap();
    let auth = fictional_auth_startup(service, "").unwrap();
    fictional_pair(read, auth)
        .unwrap()
        .open_combined_read_runtime()
        .unwrap()
}

#[test]
fn same_retained_pair_serves_existing_verified_metadata_routes() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "combined-metadata.sqlite");
    let before = fs::read(&path).unwrap();
    let runtime = opened(&path, "fictional-combined-dispatch");
    for (target, body) in [
        ("/v1/preferences/reading", json!({"auto_read":false})),
        ("/v1/preferences/ai", json!({"paused":true})),
        (
            "/v1/preferences/capabilities",
            json!({"capabilities":{"read":false,"subscribe":true,"send":false,"download":true}}),
        ),
        ("/v1/preferences/send", json!({"send_enabled":false})),
        (
            "/v1/preferences/context",
            json!({"context":{
                "message_count":3,"max_message_count":150,"token_budget":1000,"max_token_budget":48000,
                "summary_token_budget":1200,"summary_retention_days":90,
                "cache_channels":{"telegram":true,"gmail":false,"whatsapp":false,"max":false,"sms":false,"chatgpt":false,"vk":false},
                "cache_conversation_kinds":{"direct":true,"group":false,"channel":false,"unknown":false},
                "models":{"text":"MiniMax-M2.7","image":"MiniMax-M3.1-Flash"}
            }}),
        ),
    ] {
        let reply = runtime.serve_private_configured_request_at("GET", target, &HEADERS, 10.0);
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, body);
    }
    assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
    drop(runtime);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn invalid_foreign_and_unsupported_inputs_preserve_existing_refusals() {
    let fixture = Fixture::new();
    let path = configured_fixture(&fixture, "combined-metadata.sqlite");
    let before = fs::read(&path).unwrap();
    let runtime = opened(&path, "fictional-combined-dispatch");
    let foreign = opened(&path, "fictional-unrelated");
    let target = "/v1/preferences/reading";
    for (method, route) in [
        ("POST", target),
        ("GET", "/v1/workspace/events/"),
        ("GET", "/v1/accounts/"),
        ("GET", "/v1/preferences/context?owner=fictional-other"),
        ("GET", "/v1/preferences/reading?owner=fictional-other"),
        ("GET", "/v1/preferences/reading?"),
        ("GET", "/v1/preferences/%72eading"),
    ] {
        assert_eq!(
            runtime
                .serve_private_configured_request_at(method, route, &HEADERS, 10.0)
                .status,
            403
        );
    }
    for headers in [
        &[][..],
        &[("authorization", "Bearer fictional-wrong")][..],
        &[HEADERS[0], ("Authorization", "Bearer fictional-other")][..],
    ] {
        assert_eq!(
            runtime
                .serve_private_configured_request_at("GET", target, headers, 10.0)
                .status,
            503
        );
    }
    assert_eq!(
        foreign
            .serve_private_configured_request_at("GET", target, &HEADERS, 10.0)
            .status,
        503
    );
    assert_eq!(
        runtime
            .serve_private_configured_request_at("GET", target, &HEADERS, f64::NAN)
            .status,
        503
    );
    assert_eq!(runtime.dependency_state(), ReadDependencyState::Unverified);
    drop(foreign);
    drop(runtime);
    assert_eq!(fs::read(&path).unwrap(), before);
}
