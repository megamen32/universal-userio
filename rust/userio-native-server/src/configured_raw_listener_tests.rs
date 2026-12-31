use super::*;
#[test]
fn runtime_release_wire_is_exact_legacy_body_and_preserves_receiver_guards() {
    use serde_json::json;
    let verified = json!({"schema_version":1,"commit":"a".repeat(40),"manifest_sha256":"b".repeat(64),"verified":true});
    let unverified =
        json!({"schema_version":1,"commit":null,"manifest_sha256":null,"verified":false});
    let expected_verified=format!("{{\"schema_version\": 1, \"commit\": \"{}\", \"manifest_sha256\": \"{}\", \"verified\": true}}", "a".repeat(40),"b".repeat(64));
    for (body,expected) in [(verified,expected_verified),(unverified,"{\"schema_version\": 1, \"commit\": null, \"manifest_sha256\": null, \"verified\": false}".to_owned())] {
        let response=raw_runtime_response(NativeReadReply{status:200,body});
        let text=std::str::from_utf8(&response).unwrap();
        let (head,wire)=text.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200 OK"));
        assert!(head.contains("\r\nContent-Type: application/json; charset=utf-8"));
        assert!(head.contains("\r\nCache-Control: no-store"));
        assert!(head.contains("\r\nX-Content-Type-Options: nosniff"));
        assert!(head.contains(&format!("\r\nContent-Length: {}",wire.len())));
        assert_eq!(wire,expected);
    }
    for reply in [
        NativeReadReply {
            status: 200,
            body: json!({"verified":true,"foreign":"fictional"}),
        },
        NativeReadReply {
            status: 503,
            body: json!({"error":"read service unavailable"}),
        },
    ] {
        let response = raw_runtime_response(reply);
        let text = std::str::from_utf8(&response).unwrap();
        assert!(text.starts_with("HTTP/1.1 503 Service Unavailable"));
        assert!(!text.contains("foreign"));
        assert!(!text.contains("verified"));
    }
}

#[test]
fn actual_analysis_policy_wire_preserves_dynamic_legacy_bytes_and_local_errors() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../userio-read-store/tests/fixtures/owner_analysis_policy_wire.json"
    ))
    .unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let wire = &case["wire"];
        let status = wire["status"].as_u64().unwrap() as u16;
        let expected = wire["body"].as_str().unwrap();
        let body = serde_json::from_str(expected).unwrap();
        let response = raw_analysis_policy_response(NativeReadReply { status, body });
        let text = std::str::from_utf8(&response).unwrap();
        let (head, actual) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with(&format!("HTTP/1.1 {status} ")));
        assert!(head.contains("\r\nContent-Type: application/json; charset=utf-8"));
        assert!(head.contains("\r\nCache-Control: no-store"));
        assert!(head.contains("\r\nX-Content-Type-Options: nosniff"));
        assert!(head.contains(&format!("\r\nContent-Length: {}", actual.len())));
        assert_eq!(actual, expected, "{}", case["name"]);
    }
    let reply = NativeReadReply {
        status: 403,
        body: serde_json::json!({"error":"forbidden"}),
    };
    let generic = raw_response(
        Reply {
            status: 403,
            body: reply.body.clone(),
        },
        false,
    );
    assert_eq!(raw_analysis_policy_response(reply), generic);
    let reply = NativeReadReply {
        status: 503,
        body: serde_json::json!({"error":"read service unavailable"}),
    };
    let generic = raw_response(
        Reply {
            status: 503,
            body: reply.body.clone(),
        },
        false,
    );
    assert_eq!(raw_analysis_policy_response(reply), generic);
    let invalid = NativeReadReply {
        status: 200,
        body: serde_json::json!({"analysis_policy":{"foreign":"fictional"}}),
    };
    let response = raw_analysis_policy_response(invalid);
    let text = std::str::from_utf8(&response).unwrap();
    assert!(text.starts_with("HTTP/1.1 503 Service Unavailable"));
    assert!(!text.contains("foreign"));
}

#[test]
fn actual_capability_preference_wire_preserves_legacy_order_without_minting_authority() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../userio-read-store/tests/fixtures/owner_capability_preferences.json"
    ))
    .unwrap();
    for case in fixture.as_array().unwrap() {
        let caps = &case["capabilities"];
        let expected=format!("{{\"capabilities\": {{\"read\": {}, \"subscribe\": {}, \"download\": {}, \"send\": {}}}}}",caps["read"],caps["subscribe"],caps["download"],caps["send"]);
        let response = raw_capability_preferences_response(NativeReadReply {
            status: 200,
            body: serde_json::json!({"capabilities":caps}),
        });
        let text = std::str::from_utf8(&response).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 200 OK"));
        assert!(head.contains("\r\nContent-Type: application/json; charset=utf-8"));
        assert!(head.contains("\r\nCache-Control: no-store"));
        assert!(head.contains("\r\nX-Content-Type-Options: nosniff"));
        assert!(head.contains(&format!("\r\nContent-Length: {}", body.len())));
        assert_eq!(body, expected);
    }
    let denied = NativeReadReply {
        status: 503,
        body: serde_json::json!({"error":"read service unavailable"}),
    };
    let generic = raw_response(
        Reply {
            status: 503,
            body: denied.body.clone(),
        },
        false,
    );
    assert_eq!(raw_capability_preferences_response(denied), generic);
    let invalid = NativeReadReply {
        status: 200,
        body: serde_json::json!({"capabilities":{"read":true,"subscribe":true,"download":true,"send":"foreign"}}),
    };
    let response = raw_capability_preferences_response(invalid);
    let text = std::str::from_utf8(&response).unwrap();
    assert!(text.starts_with("HTTP/1.1 503 Service Unavailable"));
    assert!(!text.contains("foreign"));
}

#[test]
fn raw_context_wire_is_sent_directly_with_secure_length_and_refusal() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../userio-read-store/tests/fixtures/owner_context_wire.json"
    ))
    .unwrap();
    let expected = fixture[0]["body"].as_str().unwrap();
    let response = raw_context_wire_response(Ok(expected.as_bytes().to_vec()));
    let text = std::str::from_utf8(&response).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    assert!(head.starts_with("HTTP/1.1 200 OK"));
    assert!(head.contains("\r\nContent-Type: application/json; charset=utf-8"));
    assert!(head.contains("\r\nCache-Control: no-store"));
    assert!(head.contains("\r\nX-Content-Type-Options: nosniff"));
    assert!(head.contains(&format!("\r\nContent-Length: {}", body.len())));
    assert_eq!(body, expected);
    let denied = NativeReadReply {
        status: 403,
        body: serde_json::json!({"error":"forbidden"}),
    };
    let generic = raw_response(
        Reply {
            status: 403,
            body: denied.body.clone(),
        },
        false,
    );
    assert_eq!(raw_context_wire_response(Err(denied)), generic);
}

#[test]
fn actual_boolean_preference_wire_preserves_exact_existing_display_only_body() {
    for (path, key) in [
        ("/v1/preferences/reading", "auto_read"),
        ("/v1/preferences/ai", "paused"),
        ("/v1/preferences/send", "send_enabled"),
    ] {
        for value in [true, false] {
            let mut object = serde_json::Map::new();
            object.insert(key.to_owned(), serde_json::json!(value));
            let response = raw_boolean_preference_response(
                NativeReadReply {
                    status: 200,
                    body: serde_json::Value::Object(object),
                },
                path,
            );
            let text = std::str::from_utf8(&response).unwrap();
            let (head, body) = text.split_once("\r\n\r\n").unwrap();
            assert!(head.starts_with("HTTP/1.1 200 OK"));
            assert!(head.contains("\r\nContent-Type: application/json; charset=utf-8"));
            assert!(head.contains("\r\nCache-Control: no-store"));
            assert!(head.contains("\r\nX-Content-Type-Options: nosniff"));
            assert!(head.contains(&format!("\r\nContent-Length: {}", body.len())));
            assert_eq!(body, format!("{{\"{key}\": {value}}}"));
        }
    }
    let denied = NativeReadReply {
        status: 403,
        body: serde_json::json!({"error":"forbidden"}),
    };
    let generic = raw_response(
        Reply {
            status: 403,
            body: denied.body.clone(),
        },
        false,
    );
    assert_eq!(
        raw_boolean_preference_response(denied, "/v1/preferences/reading"),
        generic
    );
    for (path, body) in [
        (
            "/v1/preferences/reading",
            serde_json::json!({"auto_read":true,"foreign":"fictional"}),
        ),
        ("/v1/preferences/ai", serde_json::json!({"auto_read":true})),
        (
            "/v1/preferences/send",
            serde_json::json!({"send_enabled":"foreign"}),
        ),
        (
            "/v1/preferences/unknown",
            serde_json::json!({"auto_read":true}),
        ),
    ] {
        let response = raw_boolean_preference_response(NativeReadReply { status: 200, body }, path);
        let text = std::str::from_utf8(&response).unwrap();
        assert!(text.starts_with("HTTP/1.1 503 Service Unavailable"));
        assert!(!text.contains("foreign"));
    }
}

#[test]
fn actual_local_create_response_retains_201_and_json_body() {
    let reply = Reply {
        status: 201,
        body: serde_json::json!({"conversation":{"id":"fixture-local"}}),
    };
    let raw = raw_response(reply, false);
    let text = std::str::from_utf8(&raw).unwrap();
    assert!(text.starts_with("HTTP/1.1 201 Created\r\n"));
    assert!(text.ends_with("{\"conversation\":{\"id\":\"fixture-local\"}}"));
}

#[test]
fn initialized_notification_response_has_no_body() {
    let reply = Reply {
        status: 202,
        body: serde_json::Value::Null,
    };
    let raw = raw_response(reply, false);
    let text = std::str::from_utf8(&raw).unwrap();
    assert!(text.starts_with("HTTP/1.1 202 Accepted\r\n"));
    assert!(text.contains("Content-Length: 0\r\n"));
    assert!(text.ends_with("\r\n\r\n"));
}

#[test]
fn exact_probe_and_method_response_framing_without_socket() {
    for (method, target, status, allow) in [
        ("GET", "/healthz", 200, None),
        ("GET", "/readyz", 503, None),
        ("GET", "/v1/accounts", 404, None),
        ("POST", "/healthz", 405, Some("Allow: GET")),
        ("POST", "/unknown", 405, Some("Allow: ")),
    ] {
        let response = raw_response(
            userio_native_server::route(method, target),
            matches!(target, "/healthz" | "/readyz"),
        );
        let text = std::str::from_utf8(&response).unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with(&format!("HTTP/1.1 {status} ")));
        assert!(head.contains("\r\nConnection: close"));
        assert!(head.contains(&format!("\r\nContent-Length: {}", body.len())));
        match allow {
            Some(allow) => assert!(head.contains(&format!("\r\n{allow}"))),
            None => assert!(!head.contains("\r\nAllow:")),
        }
    }
}
