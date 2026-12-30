use serde_json::json;
use userio_native_server::{parse_port, route};

#[test]
fn explicit_port_only_and_no_bind_override() {
    assert_eq!(parse_port(&["--port", "0"]), Ok(0));
    assert_eq!(parse_port(&["--port", "65535"]), Ok(65535));
    for args in [
        vec![],
        vec!["--port"],
        vec!["--port", "-1"],
        vec!["--port", "65536"],
        vec!["--port", "+1"],
        vec!["--port", " 80"],
        vec!["--port", "80", "--host", "0.0.0.0"],
    ] {
        assert!(parse_port(&args).is_err());
    }
}

#[test]
fn health_is_only_process_health_and_readiness_stays_closed() {
    let health = route("GET", "/healthz");
    assert_eq!(health.status, 200);
    assert_eq!(
        health.body,
        json!({"status":"ok","service":"userio-native-server"})
    );
    let ready = route("GET", "/readyz");
    assert_eq!(ready.status, 503);
    assert_eq!(
        ready.body,
        json!({"status":"unavailable","error":"dependencies_unavailable"})
    );
}

#[test]
fn no_data_route_or_alternate_path_is_admitted() {
    for path in [
        "/",
        "/mcp",
        "/v1/conversations",
        "/v1/runtime",
        "/v1/accounts",
        "/healthz?x=1",
        "/healthz/",
        "/%68ealthz",
        "http://127.0.0.1/healthz",
    ] {
        let reply = route("GET", path);
        assert_eq!(reply.status, 404, "{path}");
        assert_eq!(reply.body, json!({"error":"route_not_available"}));
    }
    for method in ["POST", "PUT", "DELETE", "OPTIONS", "HEAD"] {
        let reply = route(method, "/healthz");
        assert_eq!(reply.status, 405);
        assert_eq!(reply.body, json!({"error":"method_not_allowed"}));
    }
}
