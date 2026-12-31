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
    (NativeConfiguredMetadataTransport { runtime: TransportRuntime::Read(runtime) }, path)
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
fn raw_header_to_actual_verified_ordinary_metadata_routes_and_unknown_refusal() {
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
        "/v1/accounts/",
        "/v1/workspace/events/",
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
        NativeConfiguredMetadataTransport { runtime: TransportRuntime::Read(runtime) }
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

fn add_primary_fixture(path: &std::path::Path) -> String {
    use crate::private_token_digest::credential_digest;
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch("CREATE TABLE workspace_triage_settings(user_id TEXT PRIMARY KEY,enabled INTEGER,threshold REAL,min_confidence REAL,revision INTEGER,updated_at REAL);
        INSERT INTO workspace_triage_settings VALUES('fictional-other-owner',0,0.2,0.9,7,11.25),('fictional-configured-owner',1,1.0,0.0,99,88.5);").unwrap();
    let linked_candidate = format!("{}.{}", "a".repeat(32), "b".repeat(64));
    for (id, owner, token, scope) in [
        (
            "direct",
            "fictional-other-owner",
            "fixture-primary-full",
            "full_access",
        ),
        (
            "denied",
            "fictional-configured-owner",
            "fixture-primary-read-disabled",
            "full_access",
        ),
        (
            "readonly",
            "fictional-other-owner",
            "fixture-primary-readonly",
            "read_only",
        ),
        (
            "linked",
            "fictional-other-owner",
            linked_candidate.as_str(),
            "full_access",
        ),
    ] {
        db.execute(
            "INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope) VALUES(?1,?2,?3,'personal','access',?4)",
            rusqlite::params![id, owner, credential_digest(token).as_slice(), scope],
        ).unwrap();
    }
    linked_candidate
}

fn primary_request(
    transport: &NativeConfiguredMetadataTransport,
    headers: &str,
    body: &serde_json::Value,
    send_body: bool,
) -> NativeReadReply {
    use std::{io::Write, net::TcpListener};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let mut client = TcpStream::connect(address).unwrap();
    let bytes = body.to_string();
    write!(
        client,
        "POST /mcp HTTP/1.1\r\nHost: {address}\r\nContent-Length: {}\r\n{headers}\r\n",
        bytes.len()
    )
    .unwrap();
    if send_body {
        client.write_all(bytes.as_bytes()).unwrap();
    }
    let (mut stream, _) = listener.accept().unwrap();
    let reply = match transport.receive_dispatch_request(&mut stream) {
        Ok(request) => {
            assert_eq!(request.method(), "POST");
            assert_eq!(request.raw_target(), "/mcp");
            transport
                .serve_dispatch_received(request)
                .expect("exact primary never falls back")
        }
        Err(reply) => reply,
    };
    drop(client);
    reply
}

#[test]
fn actual_primary_mcp_socket_stored_owner_read_and_scope_refusals() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let before = fs::read(&path).unwrap();
    let body = json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.triage.get","arguments":{"user_id":"fictional-configured-owner"}}});
    let good = "Authorization: Bearer fixture-primary-full\r\n";
    for headers in [good.to_owned(), format!("{good}Origin:\r\n")] {
        let reply = primary_request(&transport, &headers, &body, true);
        assert_eq!(reply.status, 200);
        let structured = &reply.body["result"]["structuredContent"];
        assert_eq!(reply.body["id"], 9);
        assert_eq!(structured["ok"], true);
        assert_eq!(structured["settings"]["revision"], 7);
        assert_eq!(structured["settings"]["threshold"], 0.2);
        assert_eq!(
            structured["warnings"],
            json!(["field user_id is unknown and was ignored; known: "])
        );
        assert_eq!(reply.body["result"]["isError"], false);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(
                reply.body["result"]["content"][0]["text"].as_str().unwrap()
            )
            .unwrap(),
            *structured
        );
    }
    let modern = primary_request(
        &transport,
        &format!("{good}MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: tools/call\r\nMcp-Name: userio.workspace.triage.get\r\nContent-Type: application/json\r\n"),
        &body,
        true,
    );
    assert_eq!(modern.status, 200);
    assert_eq!(modern.body["result"]["resultType"], "complete");
    assert_eq!(
        modern.body["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "universal-userio"
    );
    assert_eq!(
        modern.body["result"]["structuredContent"]["settings"]["revision"],
        7
    );
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &body,
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"]["error"],
        "read_capability_disabled"
    );
    assert_eq!(disabled.body["result"]["isError"], true);
    assert!(disabled.body["result"]["structuredContent"]
        .get("settings")
        .is_none());
    // Each refusal must occur before waiting for a body.
    for headers in [
        format!("{good}Origin: https://unverified.invalid\r\n"),
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Authorization: Bearer fixture-primary-read-disabled\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
        "Authorization: Bearer wrong\r\n".to_owned(),
        "X-UserIO-Authenticated: 1\r\nX-UserIO-Proxy-Token: fictional\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &body, false);
        assert!(matches!(reply.status, 403 | 503), "ordinary refusal");
        assert!(reply.body.get("result").is_none());
    }
    let wrong = json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.workspace.triage.set","arguments":{"enabled":false}}});
    let reply = primary_request(&transport, good, &wrong, true);
    assert!(matches!(reply.status, 403 | 503));
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn actual_primary_handshake_and_catalog_are_admitted_and_truthful() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    add_primary_fixture(&path);
    let auth = "Authorization: Bearer fixture-primary-full\r\n";
    let req = |method: &str| json!({"jsonrpc":"2.0","id":9,"method":method,"params":{}});
    let before = fs::read(&path).unwrap();
    let init = primary_request(&transport, auth, &req("initialize"), true);
    assert_eq!(init.status, 200);
    assert_eq!(init.body["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(
        init.body["result"]["serverInfo"]["name"],
        "universal-userio"
    );
    assert_eq!(
        init.body["result"]["capabilities"]["resources"]["subscribe"],
        false
    );
    let ping = primary_request(&transport, auth, &req("ping"), true);
    assert_eq!(ping.body["result"], json!({}));
    let ack = primary_request(
        &transport,
        auth,
        &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        true,
    );
    assert_eq!(ack.status, 202);
    assert!(ack.body.is_null());
    let tools = primary_request(&transport, auth, &req("tools/list"), true);
    assert_eq!(tools.status, 200);
    let names = tools.body["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(names.contains(&"userio.workspace.triage.get"));
    assert!(names.contains(&"userio.profile_share.list"));
    assert!(!names.contains(&"userio.messages.send"));
    assert!(!names.contains(&"userio.channels.read"));
    let resources = primary_request(&transport, auth, &req("resources/list"), true);
    assert_eq!(
        resources.body["result"]["resources"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        primary_request(&transport, auth, &req("resources/templates/list"), true).body["result"]
            ["resourceTemplates"],
        json!([])
    );
    let modern = format!("{auth}MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: server/discover\r\nContent-Type: application/json\r\n");
    let discovered = primary_request(&transport, &modern, &req("server/discover"), true);
    assert_eq!(discovered.status, 200);
    assert_eq!(discovered.body["result"]["resultType"], "complete");
    assert_eq!(discovered.body["result"]["cacheScope"], "private");
    let modern_init = modern.replace("Mcp-Method: server/discover", "Mcp-Method: initialize");
    let refused = primary_request(&transport, &modern_init, &req("initialize"), true);
    assert_eq!(refused.status, 404);
    assert_eq!(refused.body["error"]["code"], -32601);

    let service = format!("Authorization: {AUTH}\r\n");
    let service_list = primary_request(&transport, &service, &req("tools/list"), true);
    assert_eq!(service_list.body["result"]["tools"], json!([]));
    let service_init = primary_request(&transport, &service, &req("initialize"), true);
    assert!(service_init.body["result"]["capabilities"]
        .get("resources")
        .is_none());
    for bad in [
        "Authorization: Bearer wrong\r\n",
        "Authorization: Bearer fixture-primary-readonly\r\n",
    ] {
        let reply = primary_request(&transport, bad, &req("initialize"), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn actual_primary_triage_set_admission_refuses_without_verified_writer() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='fictional-other-owner' AND key='capability:send';
        DELETE FROM user_preferences WHERE user_id='fictional-configured-owner' AND key='capability:send';
        INSERT INTO user_preferences VALUES
        ('fictional-other-owner','send_enabled','1',0),
        ('fictional-configured-owner','send_enabled','0',0);").unwrap();
    drop(db);
    let direct = "Authorization: Bearer fixture-primary-full\r\n";
    let configured = format!("Authorization: {AUTH}\r\n");
    let request = |args: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.triage.set","arguments":args}})
    };
    let patch = request(json!({"enabled":"false","threshold":"0.2","min_confidence":null}));
    let default_patch = json!({"jsonrpc":"2.0","id":10,"method":"tools/call",
        "params":{"name":"userio.workspace.policy.set_default","arguments":{"conversation_kind":"direct","enabled":"false"}}});
    let prepare_patch = json!({"jsonrpc":"2.0","id":11,"method":"tools/call",
        "params":{"name":"userio.messages.prepare","arguments":{"conversation_id":"fictional-chat","text":"fictional message","request_id":"fictional-request"}}});
    let status_patch = json!({"jsonrpc":"2.0","id":12,"method":"tools/call",
        "params":{"name":"userio.draft.status","arguments":{"conversation_id":"fictional-chat","request_id":"fictional-request"}}});
    let replay_patch = json!({"jsonrpc":"2.0","id":13,"method":"tools/call",
        "params":{"name":"userio.messages.send","arguments":{"draft_id":"fictional-draft","confirm":true,"expected_chat_id":"fictional-chat","expected_text":"fictional message","expected_attachments":[]}}});
    let edit_patch = json!({"jsonrpc":"2.0","id":14,"method":"tools/call",
        "params":{"name":"userio.draft.update","arguments":{"draft_id":"fictional-draft","body":"changed"}}});
    let delete_patch = json!({"jsonrpc":"2.0","id":15,"method":"tools/call",
        "params":{"name":"userio.draft.delete","arguments":{"draft_id":"fictional-draft"}}});





    let before = fs::read(&path).unwrap();
    for headers in [direct, configured.as_str()] {
        let reply = primary_request(&transport, headers, &patch, true);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.body["result"]["structuredContent"],
            json!({"ok":false,"error":"send_capability_disabled"})
        );
        let unknown = primary_request(
            &transport,
            headers,
            &request(json!({"user_id":"fictional-other-owner"})),
            true,
        );
        assert_eq!(unknown.status, 400);
        assert!(unknown.body.get("result").is_none());
        let reply = primary_request(&transport, headers, &default_patch, true);
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["result"]["structuredContent"], json!({"ok":false,"error":"send_capability_disabled"}));
        let reply = primary_request(&transport, headers, &prepare_patch, true);
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["result"]["structuredContent"], json!({"ok":false,"error":"send_capability_disabled"}));
        let reply = primary_request(&transport, headers, &status_patch, true);
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["result"]["structuredContent"], json!({"ok":false,"error":"send_capability_disabled"}));
        let reply = primary_request(&transport, headers, &replay_patch, true);
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["result"]["structuredContent"], json!({"ok":false,"error":"send_capability_disabled"}));
        for patch in [&edit_patch,&delete_patch]{
            let reply=primary_request(&transport,headers,patch,true);
            assert_eq!(reply.status,200);
            assert_eq!(reply.body["result"]["structuredContent"],json!({"ok":false,"error":"send_capability_disabled"}));
        }
    }
    let readonly = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-readonly\r\n",
        &patch,
        false,
    );
    assert!(matches!(readonly.status, 403 | 503));
    assert!(readonly.body.get("result").is_none());
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "INSERT INTO user_preferences VALUES('fictional-configured-owner','capability:send','1',0)",
        [],
    )
    .unwrap();
    drop(db);
    let enabled = fs::read(&path).unwrap();
    // Read capability for the service owner is still disabled. The distinct
    // send gate is positive, but the selected read runtime owns no writer.
    let unavailable = primary_request(&transport, &configured, &patch, true);
    assert_eq!(unavailable.status, 503);
    assert_eq!(
        unavailable.body,
        json!({"error":"primary MCP writer unavailable"})
    );
    let default_refused = primary_request(&transport, &configured, &default_patch, true);
    assert_eq!(default_refused.status, 503);
    assert_eq!(default_refused.body, json!({"error":"primary MCP writer unavailable"}));
    let prepare_refused = primary_request(&transport, &configured, &prepare_patch, true);
    assert_eq!(prepare_refused.status, 503);
    assert_eq!(prepare_refused.body, json!({"error":"primary MCP writer unavailable"}));
    let status_refused = primary_request(&transport, &configured, &status_patch, true);
    assert_eq!(status_refused.status, 503);
    assert_eq!(status_refused.body, json!({"error":"primary MCP writer unavailable"}));
    let replay_refused = primary_request(&transport, &configured, &replay_patch, true);
    assert_eq!(replay_refused.status, 503);
    assert_eq!(replay_refused.body, json!({"error":"primary MCP writer unavailable"}));
    for patch in [&edit_patch,&delete_patch]{
        let refused=primary_request(&transport,&configured,patch,true);
        assert_eq!(refused.status,503);
        assert_eq!(refused.body,json!({"error":"primary MCP writer unavailable"}));
    }
    let refused = primary_request(&transport, direct, &patch, true);
    assert_eq!(
        refused.body["result"]["structuredContent"]["error"],
        "send_capability_disabled"
    );
    let tools = primary_request(
        &transport,
        &configured,
        &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        true,
    );
    assert!(!tools
        .body
        .to_string()
        .contains("userio.workspace.triage.set"));
    assert!(!tools.body.to_string().contains("userio.workspace.policy.set_default"));
    assert!(!tools.body.to_string().contains("userio.messages.prepare"));
    assert!(!tools.body.to_string().contains("userio.draft.status"));
    assert!(!tools.body.to_string().contains("userio.messages.send"));
    assert!(!tools.body.to_string().contains("userio.draft.update"));
    assert!(!tools.body.to_string().contains("userio.draft.delete"));
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), enabled);
}

#[test]
fn actual_primary_mcp_configured_service_dispatch_retains_exact_owner_scope() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    add_primary_fixture(&path);
    let auth = format!("Authorization: {AUTH}\r\nSec-Fetch-Site: same-origin\r\n");
    let call = |tool: &str, arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
            "params":{"name":tool,"arguments":arguments}})
    };
    let triage = call(
        "userio.workspace.triage.get",
        json!({"user_id":"fictional-other-owner"}),
    );
    let before = fs::read(&path).unwrap();
    let disabled = primary_request(&transport, &auth, &triage, true);
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"]["error"],
        "read_capability_disabled"
    );
    assert!(disabled.body["result"]["structuredContent"]
        .get("settings")
        .is_none());
    assert_eq!(fs::read(&path).unwrap(), before);

    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner'
        AND key='capability:read'",
        [],
    )
    .unwrap();
    drop(db);
    let enabled = fs::read(&path).unwrap();
    let reply = primary_request(&transport, &auth, &triage, true);
    assert_eq!(reply.status, 200);
    let result = &reply.body["result"]["structuredContent"];
    assert_eq!(result["settings"]["revision"], 99);
    assert_eq!(result["settings"]["threshold"], 1.0);
    assert_eq!(
        result["warnings"],
        json!(["field user_id is unknown and was ignored; known: "])
    );
    assert_ne!(result["settings"]["revision"], 7);

    for tool in ["userio.profile_share.list", "userio.channels.read"] {
        let reply = primary_request(&transport, &auth, &call(tool, json!({})), true);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    let disabled_write = primary_request(
        &transport,
        &auth,
        &call("userio.workspace.triage.set", json!({"enabled":false})),
        true,
    );
    assert_eq!(disabled_write.status, 200);
    assert_eq!(
        disabled_write.body["result"]["structuredContent"],
        json!({"ok":false,"error":"send_capability_disabled"})
    );
    let origin = format!("{auth}Origin: https://unverified.invalid\r\n");
    let refused = primary_request(&transport, &origin, &triage, false);
    assert!(matches!(refused.status, 403 | 503));
    assert!(refused.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), enabled);
}

#[test]
fn raw_configured_webhook_metadata_has_no_resource_read_grant() {
    let f = Fixture::new();
    let path = configured_fixture(&f, "raw-webhook-metadata.sqlite");
    let edit = rusqlite::Connection::open(&path).unwrap();
    edit.execute_batch(
        "CREATE TABLE user_webhook_settings(user_id TEXT PRIMARY KEY,enabled INTEGER,
           endpoint TEXT,secret_ref TEXT,include_message_text INTEGER,
           last_attempt_at REAL,last_success_at REAL,last_error TEXT,cursor INTEGER);
         INSERT INTO user_webhook_settings VALUES
           ('fictional-configured-owner',1,'https://fictional.invalid/own',
            'fictional-secret-presence-only',0,10.5,9.25,'fictional error',77),
           ('fictional-other-owner',0,'https://fictional.invalid/foreign',
            'foreign-secret-marker',1,NULL,NULL,'foreign error',88);",
    )
    .unwrap();
    drop(edit);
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
    let transport = NativeConfiguredMetadataTransport { runtime: TransportRuntime::Read(runtime) };
    let other_f = Fixture::new();
    let (other, _) = fixture(&other_f);
    let target = "/v1/webhooks/incoming";
    let good = format!("Authorization: {AUTH}\r\n");
    let expected = json!({
        "configured":true,"enabled":true,"endpoint":"https://fictional.invalid/own",
        "include_message_text":false,"secret_configured":true,
        "last_attempt_at":10.5,"last_success_at":9.25,"last_error":"fictional error"
    });

    // Configured service owner has read=false in configured_fixture. This is
    // legacy self configuration display, not a resource read capability.
    let before = fs::read(&path).unwrap();
    let req = request(&transport, "GET", target, &good).unwrap();
    let reply = transport.serve_received(req).unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, expected);
    assert_eq!(fs::read(&path).unwrap(), before);
    let text = reply.body.to_string();
    for hidden in [
        "fictional-secret-presence-only",
        "foreign",
        "cursor",
        "secret_ref",
    ] {
        assert!(!text.contains(hidden));
    }

    for headers in ["Authorization: Bearer fictional-other\r\n", ""] {
        let req = request(&transport, "GET", target, headers).unwrap();
        assert_eq!(transport.serve_received(req).unwrap().status, 503);
    }
    let req = request(&transport, "POST", target, &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 403);
    let req = request(&transport, "GET", target, &good).unwrap();
    assert_eq!(other.serve_received(req).unwrap().status, 403);
    for alias in [
        "/v1/webhooks/incoming?owner=fictional-other-owner",
        "/v1/webhooks/incoming?",
        "/v1/webhooks/incoming/",
        "/v1/webhooks/%69ncoming",
    ] {
        let req = request(&transport, "GET", alias, &good).unwrap();
        assert!(transport.serve_received(req).is_none());
    }
    // A genuinely successful metadata response does not activate resource
    // reads or sending. The capability response remains unchanged.
    let req = request(&transport, "GET", "/v1/preferences/capabilities", &good).unwrap();
    let capability = transport.serve_received(req).unwrap();
    assert_eq!(capability.body["capabilities"]["read"], false);
    assert_eq!(capability.body["capabilities"]["send"], false);
    assert_eq!(fs::read(&path).unwrap(), before);

    let edit = rusqlite::Connection::open(&path).unwrap();
    edit.execute(
        "UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'",
        [],
    )
    .unwrap();
    drop(edit);
    let before = fs::read(&path).unwrap();
    let req = request(&transport, "GET", target, &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().body, expected);
    assert_eq!(fs::read(&path).unwrap(), before);

    let edit = rusqlite::Connection::open(&path).unwrap();
    edit.execute(
        "UPDATE user_webhook_settings SET secret_ref=x'0102' WHERE user_id='fictional-configured-owner'",
        [],
    )
    .unwrap();
    drop(edit);
    let before = fs::read(&path).unwrap();
    let req = request(&transport, "GET", target, &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 503);
    assert_eq!(fs::read(&path).unwrap(), before);

    let edit = rusqlite::Connection::open(&path).unwrap();
    edit.execute(
        "DELETE FROM user_webhook_settings WHERE user_id='fictional-configured-owner'",
        [],
    )
    .unwrap();
    drop(edit);
    let before = fs::read(&path).unwrap();
    let req = request(&transport, "GET", target, &good).unwrap();
    let reply = transport.serve_received(req).unwrap();
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body,
        json!({
            "configured":false,"enabled":false,"endpoint":"","include_message_text":false,
            "secret_configured":false,"last_attempt_at":null,"last_success_at":null,"last_error":""
        })
    );
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn real_dispatch_preserves_metadata_probe_fallback_and_foreign_receipt_refusal() {
    use std::{io::Write, net::TcpListener};
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let other_f = Fixture::new();
    let (other, _) = fixture(&other_f);
    let linked = add_primary_fixture(&path);
    let before = fs::read(&path).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    for target in ["/v1/preferences/reading", "/healthz", "/mcp", "/mcp?x=1"] {
        let mut client = TcpStream::connect(addr).unwrap();
        write!(
            client,
            "GET {target} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: {AUTH}\r\n\r\n"
        )
        .unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        let request = transport.receive_dispatch_request(&mut stream).unwrap();
        assert_eq!(request.method(), "GET");
        assert_eq!(request.raw_target(), target);
        match target {
            "/v1/preferences/reading" => assert_eq!(
                transport.serve_dispatch_received(request).unwrap().body,
                json!({"auto_read":false})
            ),
            _ => assert!(transport.serve_dispatch_received(request).is_none()),
        }
    }

    // Exact primary head is pending on this socket. A foreign retained
    // transport must refuse before reading a body that was never sent.
    let mut client = TcpStream::connect(addr).unwrap();
    write!(client, "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer fixture-primary-full\r\nContent-Length: 99\r\n\r\n").unwrap();
    let (mut stream, _) = listener.accept().unwrap();
    let request = transport.receive_dispatch_request(&mut stream).unwrap();
    assert_eq!(other.serve_dispatch_received(request).unwrap().status, 403);
    drop(stream);
    drop(client);

    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"userio.workspace.triage.get"}});
    for headers in [
        "Authorization: Bearer fixture-primary-full\r\nOrigin: https://unverified.invalid\r\n"
            .to_owned(),
        format!("Authorization: Bearer {linked}\r\n"),
    ] {
        let reply = primary_request(&transport, &headers, &body, false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    drop(other);
    drop(transport);
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn raw_conversation_list_retains_owner_query_and_actual_read_policy() {
    let f = Fixture::new();
    let path = configured_fixture(&f, "raw-configured-conversations.sqlite");
    let edit = rusqlite::Connection::open(&path).unwrap();
    // Same toy collision/preview/policy facts as the legacy list fixture,
    // with the actual startup schema's additional required columns.
    edit.execute_batch(
        "INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,
           identity_id,updated_at,account_ref,peer_id,conversation_kind) VALUES
           ('fictional-configured-owner','same','own-same','route','telegram','local','fixture-id',2,'telegram:10','20','direct'),
           ('fictional-configured-owner','other-account','own-other','route','telegram','local-other',NULL,98,'telegram:11','21','group'),
           ('fictional-other-owner','same','other-same','route','telegram','foreign',NULL,900,'telegram:10','20','direct'),
           ('fictional-other-owner','foreign-only','other-only','route','telegram','foreign-only',NULL,901,'telegram:999','22','direct');
         INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at) VALUES
           ('fictional-configured-owner','telegram','m','same','local','[image]',3),
           ('fictional-configured-owner','telegram','earlier','same','local','actual fixture text 😀',1),
           ('fictional-configured-owner','telegram','other','other-account','local-other','local other account',97),
           ('fictional-other-owner','telegram','m','same','foreign','foreign content',900),
           ('fictional-other-owner','telegram','other','foreign-only','foreign-only','foreign account content',901);
         INSERT INTO telegram_read_state(user_id,account_ref,peer_id,unread_count,unread_observed_at) VALUES
           ('fictional-configured-owner','telegram:10','20',2,3.5),
           ('fictional-other-owner','telegram:10','20',99,900.5);
         INSERT INTO contact_names(user_id,source,sender,name,is_explicit,updated_at) VALUES
           ('fictional-configured-owner','telegram','local','Fixture display',1,0),
           ('fictional-other-owner','telegram','foreign','Foreign display',1,0);
         INSERT INTO workspace_chat_rules(user_id,conversation_id,action,reason,created_at,updated_at) VALUES
           ('fictional-configured-owner','same','allow','fixture rule',0,0),
           ('fictional-other-owner','same','ignore','foreign rule',0,0);
         INSERT INTO user_preferences VALUES
           ('fictional-configured-owner','workspace_policy_revision','7',0),
           ('fictional-other-owner','workspace_policy_revision','99',0);",
    ).unwrap();
    drop(edit);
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
    let transport = NativeConfiguredMetadataTransport { runtime: TransportRuntime::Read(runtime) };
    let other_f = Fixture::new();
    let (other, _) = fixture(&other_f);
    let good = format!("Authorization: {AUTH}\r\n");
    let reference: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/private_read_http_list.json"
    ))
    .unwrap();
    let case = &reference["cases"][0];
    let route = format!("/v1/conversations?{}", case["raw_query"].as_str().unwrap());
    let policy_route = "/v1/conversations/same/analysis-policy";
    let policy_expected = json!({"analysis_policy":case["python_response"]["body"]["conversations"][0]["analysis_policy"]});
    let req = request(&transport, "GET", policy_route, &good).unwrap();
    let denied_policy = transport.serve_received(req).unwrap();
    assert_eq!(denied_policy.status, 403);
    assert_eq!(
        denied_policy.body,
        json!({"error":"read_capability_disabled"})
    );
    // Resource list checks read before query validity, unlike self metadata.
    let before = fs::read(&path).unwrap();
    let req = request(
        &transport,
        "GET",
        "/v1/conversations?conversation_ids=",
        &good,
    )
    .unwrap();
    let denied = transport.serve_received(req).unwrap();
    assert_eq!(denied.status, 403);
    assert_eq!(denied.body, json!({"error":"read_capability_disabled"}));
    assert_eq!(fs::read(&path).unwrap(), before);

    let edit = rusqlite::Connection::open(&path).unwrap();
    edit.execute(
        "UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'",
        [],
    ).unwrap();
    drop(edit);
    let before = fs::read(&path).unwrap();
    for target in [
        policy_route,
        "/v1/conversations/%73ame/analysis-policy?owner=fictional-other-owner",
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, policy_expected);
    }
    for target in [
        "/v1/conversations/foreign-only/analysis-policy",
        "/v1/conversations/%2573ame/analysis-policy",
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 404);
        assert_eq!(reply.body, json!({"error":"conversation not found"}));
    }
    for headers in ["", "Authorization: Bearer fictional-other\r\n"] {
        let req = request(&transport, "GET", policy_route, headers).unwrap();
        assert_eq!(transport.serve_received(req).unwrap().status, 503);
    }
    let req = request(&transport, "POST", policy_route, &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 403);
    let req = request(&transport, "GET", policy_route, &good).unwrap();
    assert_eq!(other.serve_received(req).unwrap().status, 403);
    for alias in [
        "/v1/conversations/same/analysis-policy/",
        "/v1/conversations/same/%61nalysis-policy",
        "/v1/conversations/same/phone-history",
    ] {
        let req = request(&transport, "GET", alias, &good).unwrap();
        assert!(transport.serve_received(req).is_none());
    }
    for target in [
        route.clone(),
        format!("{route}&owner=fictional-other-owner"),
        "/v1/conversations?source=&source=%20Telegram%20&source=foreign&account_ref=telegram%3A10&conversation_ids=same".to_owned(),
    ] {
        let req = request(&transport, "GET", &target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, case["python_response"]["body"]);
        assert!(!reply.body.to_string().contains("foreign"));
    }
    for target in [
        "/v1/conversations?conversation_ids=foreign-only",
        "/v1/conversations?account_ref=telegram%3A999",
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        assert_eq!(
            transport.serve_received(req).unwrap().body,
            json!({"conversations":[]})
        );
    }
    for target in [
        "/v1/conversations?conversation_ids=",
        "/v1/conversations?conversation_ids=same&conversation_ids=foreign-only",
        "/v1/conversations?conversation_ids=invalid%20id",
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 400);
        assert_eq!(reply.body, json!({"error":"invalid conversation_ids"}));
    }
    for headers in ["Authorization: Bearer fictional-other\r\n", ""] {
        let req = request(&transport, "GET", &route, headers).unwrap();
        assert_eq!(transport.serve_received(req).unwrap().status, 503);
    }
    let req = request(&transport, "POST", &route, &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 403);
    let req = request(&transport, "GET", &route, &good).unwrap();
    assert_eq!(other.serve_received(req).unwrap().status, 403);
    for alias in [
        "/v1/%63onversations?source=telegram",
        "/v1/conversations/",
        "/v1/conversations/same",
    ] {
        let req = request(&transport, "GET", alias, &good).unwrap();
        assert!(transport.serve_received(req).is_none());
    }
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn actual_primary_channels_list_stored_owner_scope_post_page_filters_and_refusals() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
          ('fictional-other-owner','own-new','own-new','route','telegram','Own new',1,'telegram:10','peer1'),
          ('fictional-other-owner','own-old','own-old','route','telegram','Own old',2,'telegram:10','peer2'),
          ('fictional-configured-owner','foreign-only','foreign-only','route','telegram','Foreign only',999,'telegram:10','peer3'),
          ('fictional-configured-owner','own-new','same-id-foreign','route','telegram','Foreign same id',999,'telegram:10','peer4');
         INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at) VALUES
          ('fictional-other-owner','telegram','new','own-new','sender','own preview newest',30),
          ('fictional-other-owner','telegram','old','own-old','sender','own preview older',10),
          ('fictional-configured-owner','telegram','foreign','foreign-only','sender','foreign only preview',5000),
          ('fictional-configured-owner','telegram','same','own-new','sender','foreign same id preview',6000);",
    ).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.channels.list","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"channel":"telegram","limit":"2","user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    let structured = &reply.body["result"]["structuredContent"];
    assert_eq!(
        structured["chats"],
        json!([
            {"id":"own-new","channel":"telegram","title":"Own new","last_message_snippet":"own preview newest","unread":1},
            {"id":"own-old","channel":"telegram","title":"Own old","last_message_snippet":"own preview older","unread":1},
        ])
    );
    assert_eq!(structured["warnings"], json!(["field user_id is unknown and was ignored; known: channel, limit, ignored_chats, search, scope, mode, match_type, offset, conversation_ids, account_ref"]));
    assert!(!structured.to_string().contains("foreign"));

    // Legacy selection applies the global page LIMIT before post-filters.
    for args in [
        json!({"channel":"telegram","limit":1,"conversation_ids":["own-old"]}),
        json!({"channel":"telegram","limit":1,"ignored_chats":["own-new"]}),
        json!({"channel":"telegram","conversation_ids":["foreign-only"]}),
        json!({"channel":"telegram","conversation_ids":[]}),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.body["result"]["structuredContent"],
            json!({"ok":true,"chats":[]})
        );
    }
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"channel":"telegram","limit":1,"offset":99})),
        true,
    );
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"]["chats"][0]["id"],
        "own-new"
    );

    // Distinct live/provider/search and unproved account scope never get
    // silently redirected to the stored list, and no catalog is advertised.
    for args in [
        json!({"channel":"sms"}),
        json!({"channel":"max"}),
        json!({"channel":"chatgpt"}),
        json!({"search":"fictional words"}),
        json!({"account_ref":"telegram:10"}),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({"channel":"telegram"})),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"],
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call(json!({})), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);

    // Re-check the actual schema in the same list read snapshot rather than
    // trusting a startup receipt after a later malformed owner collation.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE contact_names RENAME TO old_contact_names;
        CREATE TABLE contact_names(user_id TEXT COLLATE NOCASE NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,name TEXT NOT NULL,is_explicit INTEGER NOT NULL,PRIMARY KEY(user_id,source,sender));").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({"channel":"telegram"})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn raw_workspace_events_retains_owner_cursor_and_read_permission() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
      ('fictional-configured-owner','direct','own','route','fixture','local',1,'account','peer','direct'),
      ('fictional-other-owner','direct','foreign','other-route','fixture','foreign',2,'other-account','other-peer','direct');
      INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,sender_is_bot) VALUES
      ('fictional-configured-owner','fixture','m1','direct','fictional sender','fictional body',1.25,1),
      ('fictional-other-owner','fixture','m1','direct','foreign sender','foreign body',2.25,0);
      INSERT INTO workspace_events(seq,user_id,source,message_id,conversation_id,eligible,reconciled) VALUES
      (1,'fictional-configured-owner','fixture','m1','direct',1,0),
      (2,'fictional-other-owner','fixture','m1','direct',1,0),
      (9,'fictional-configured-owner','fixture','missing','direct',1,0);").unwrap();
    drop(db);
    let good = format!("Authorization: {AUTH}\r\n");
    let route = "/v1/workspace/events?after=0&limit=2";
    for target in [route, "/v1/workspace/events?owner=fictional-other-owner"] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 403);
        assert_eq!(reply.body, json!({"error":"read_capability_disabled"}));
    }
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'",[]).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let expected = json!({"schema":"universal.workspace-events.v1","events":[{"seq":1,"source":"fixture","message_id":"m1","conversation_id":"direct","sender":"fictional sender","body":"fictional body","received_at":1.25,"direction":"incoming","sender_is_bot":1,"route_id":"route","account_ref":"account","peer_id":"peer","conversation_kind":"direct"}],"cursor":1,"head":9});
    for target in [
        route,
        "/v1/workspace/events",
        "/v1/workspace/events?after=&limit=2&limit=&owner=",
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, expected);
    }
    let req = request(&transport, "GET", "/v1/workspace/events?after=1", &good).unwrap();
    assert_eq!(
        transport.serve_received(req).unwrap().body,
        json!({"schema":"universal.workspace-events.v1","events":[],"head":9,"cursor":1})
    );
    for (target, error) in [
        (
            "/v1/workspace/events?owner=fictional-other-owner",
            "invalid workspace event query",
        ),
        (
            "/v1/workspace/events?after=0&after=1",
            "invalid workspace event query",
        ),
        (
            "/v1/workspace/events?after=-1",
            "invalid workspace event cursor or limit",
        ),
        (
            "/v1/workspace/events?limit=101",
            "invalid workspace event cursor or limit",
        ),
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 400);
        assert_eq!(reply.body, json!({"error":error}));
    }
    for headers in ["", "Authorization: Bearer fictional-other\r\n"] {
        let req = request(&transport, "GET", route, headers).unwrap();
        assert_eq!(transport.serve_received(req).unwrap().status, 503);
    }
    let req = request(&transport, "POST", route, &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 403);
    let req = request(&transport, "GET", route, &good).unwrap();
    let f2 = Fixture::new();
    let (other, _) = fixture(&f2);
    assert_eq!(other.serve_received(req).unwrap().status, 403);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn actual_primary_exclusions_list_same_owner_orphans_and_refusal() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
          ('fictional-other-owner','same','own','route','telegram','Own chat',1,'telegram:10','peer1'),
          ('fictional-configured-owner','same','foreign','route','telegram','Foreign same id',999,'telegram:10','peer2'),
          ('fictional-configured-owner','orphan','foreign-orphan','route','telegram','Foreign orphan',999,'telegram:10','peer3');
         INSERT INTO workspace_exclusions(user_id,conversation_id,source,reason,created_at,updated_at) VALUES
          ('fictional-other-owner','same','telegram','Own reason',1,5),
          ('fictional-other-owner','orphan','sms','Own orphan',2,9),
          ('fictional-configured-owner','same','telegram','Foreign reason',1,99);"
    ).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.exclusions.list","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"],
        json!({"ok":true,"exclusions":[
        {"conversation_id":"orphan","source":"sms","chat_name":null,"reason":"Own orphan","created_at":2.0,"updated_at":9.0},
        {"conversation_id":"same","source":"telegram","chat_name":"Own chat","reason":"Own reason","created_at":1.0,"updated_at":5.0}
    ],"warnings":["field user_id is unknown and was ignored; known: "]})
    );
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({})),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"],
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call(json!({})), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE workspace_exclusions RENAME TO old_workspace_exclusions;
        CREATE TABLE workspace_exclusions(user_id TEXT COLLATE NOCASE NOT NULL,conversation_id TEXT NOT NULL,source TEXT NOT NULL,reason TEXT NOT NULL DEFAULT '',created_at REAL NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,conversation_id));").unwrap();
    drop(db);
    let modified = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), modified);
}

#[test]
fn raw_account_public_metadata_is_owner_scoped_and_never_grants_capabilities() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
      ('fictional-configured-owner','phone:sip:fixture','phone','Fixture phone',1,1,'fictional-reference',1),
      ('fictional-other-owner','phone:sip:fixture','phone','Foreign phone',1,1,'foreign-reference',1),
      ('fictional-other-owner','foreign-dependent','gmail','Foreign dependent',1,1,'foreign-reference',1);
      INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
      ('fictional-configured-owner','same','own','route','phone','local',1,'phone:sip:fixture','peer','direct'),
      ('fictional-other-owner','same','foreign','route','phone','foreign',999,'phone:sip:fixture','peer','direct');
      INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at) VALUES
      ('fictional-configured-owner','phone','m','same','local','fictional body',12.5),
      ('fictional-other-owner','phone','m','same','foreign','foreign body',999);").unwrap();
    drop(db);
    let good = format!("Authorization: {AUTH}\r\n");
    let expected = json!({"accounts":[{"id":"phone:sip:fixture","provider":"phone","display_name":"Fixture phone","capabilities":[],"enabled":true,"source":"phone","last_message_at":12.5,"can_disconnect":true,"disconnect_reason":""}]});
    let before = fs::read(&path).unwrap();
    for target in [
        "/v1/accounts",
        "/v1/accounts?owner=fictional-other-owner",
        "/v1/accounts?",
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, expected);
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key IN ('capability:read','capability:send')",[]).unwrap();
    drop(db);
    let req = request(&transport, "GET", "/v1/accounts", &good).unwrap();
    let reply = transport.serve_received(req).unwrap();
    let mut enabled = expected.clone();
    enabled["accounts"][0]["capabilities"] = json!(["read", "reply"]);
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body, enabled);
    for headers in ["", "Authorization: Bearer fictional-other\r\n"] {
        let req = request(&transport, "GET", "/v1/accounts", headers).unwrap();
        assert_eq!(transport.serve_received(req).unwrap().status, 503);
    }
    let req = request(&transport, "POST", "/v1/accounts", &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 403);
    let f2 = Fixture::new();
    let (other, _) = fixture(&f2);
    let req = request(&transport, "GET", "/v1/accounts", &good).unwrap();
    assert_eq!(other.serve_received(req).unwrap().status, 403);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES ('fictional-configured-owner','own-dependent','gmail','Binding required',1,1,'fictional-reference',1)",[]).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let req = request(&transport, "GET", "/v1/accounts", &good).unwrap();
    let reply = transport.serve_received(req).unwrap();
    assert_eq!(reply.status, 500);
    assert_eq!(reply.body, json!({"error":"account list unavailable"}));
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn actual_primary_claim_log_positive_event_owner_scope_and_refusals() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE workspace_claims (
            user_id TEXT NOT NULL,event_seq INTEGER NOT NULL,
            worker_id TEXT NOT NULL,lease_token_hash TEXT NOT NULL,
            status TEXT NOT NULL,lease_expires_at REAL NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 1,claimed_at REAL NOT NULL,
            updated_at REAL NOT NULL,completed_at REAL,last_error TEXT,
            PRIMARY KEY(user_id,event_seq));
         CREATE INDEX workspace_claims_user_status_idx ON workspace_claims(user_id,status,lease_expires_at,event_seq);
         CREATE TABLE workspace_claim_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,event_seq INTEGER NOT NULL,
            worker_id TEXT NOT NULL,action TEXT NOT NULL,at REAL NOT NULL,detail TEXT);
         CREATE INDEX workspace_claim_log_event_idx ON workspace_claim_log(user_id,event_seq,id);
         INSERT INTO workspace_claims VALUES
          ('fictional-other-owner',7,'own-worker','never-output','claimed',50.5,2,1.25,9.5,NULL,NULL),
          ('fictional-configured-owner',7,'foreign-worker','never-output','completed',99,1,1,9,10,'foreign error'),
          ('fictional-configured-owner',8,'foreign-only','never-output','completed',99,1,1,9,10,NULL);
         INSERT INTO workspace_claim_log VALUES
          (5,'fictional-other-owner',7,'own-worker','renew',9.5,NULL),
          (1,'fictional-other-owner',7,'own-worker','claim',1.25,'own detail'),
          (3,'fictional-configured-owner',7,'foreign-worker','complete',10,'foreign detail'),
          (9,'fictional-other-owner',8,'orphan','fail',4,'orphan detail');"
    ).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.claim_log","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"event_seq":"7","user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    let body = &reply.body["result"]["structuredContent"];
    assert_eq!(
        body["claim"],
        json!({"event_seq":7,"worker_id":"own-worker","status":"claimed","lease_expires_at":50.5,"attempts":2,"claimed_at":1.25,"updated_at":9.5,"completed_at":null,"last_error":null})
    );
    assert_eq!(
        body["log"],
        json!([
            {"id":1,"event_seq":7,"worker_id":"own-worker","action":"claim","at":1.25,"detail":"own detail"},
            {"id":5,"event_seq":7,"worker_id":"own-worker","action":"renew","at":9.5,"detail":null}
        ])
    );
    assert_eq!(
        body["warnings"],
        json!(["field user_id is unknown and was ignored; known: event_seq"])
    );
    assert!(!body.to_string().contains("never-output") && !body.to_string().contains("foreign"));
    for (event, error) in [
        (json!(8), "workspace claim not found"),
        (json!(0), "event_seq must be a positive integer"),
        (json!(-1), "event_seq must be a positive integer"),
        (json!(null), "event_seq must be a positive integer"),
    ] {
        let reply = primary_request(&transport, good, &call(json!({"event_seq":event})), true);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.body["result"]["structuredContent"],
            json!({"ok":false,"error":error})
        );
    }
    for args in [
        json!({}),
        json!({"event_seq":true}),
        json!({"event_seq":1.25}),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 400);
        assert!(reply.body.get("result").is_none());
    }
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({"event_seq":7})),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"],
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call(json!({"event_seq":7})), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE workspace_claim_log RENAME TO old_log;
        CREATE TABLE workspace_claim_log(id INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT COLLATE NOCASE NOT NULL,event_seq INTEGER NOT NULL,worker_id TEXT NOT NULL,action TEXT NOT NULL,at REAL NOT NULL,detail TEXT);").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({"event_seq":7})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn actual_primary_workspace_policy_get_own_defaults_revision_and_refusals() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO workspace_policy_defaults(user_id,conversation_kind,enabled,updated_at) VALUES
        ('fictional-other-owner','direct',0,1),('fictional-other-owner','group',1,1),
        ('fictional-configured-owner','direct',1,99),('fictional-configured-owner','channel',1,99);
        INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','workspace_policy_revision','7',1),('fictional-configured-owner','workspace_policy_revision','99',99);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.policy.get","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"],
        json!({"ok":true,"defaults":{
        "direct":false,"group":true,"channel":false,"unknown":false,"telegram_bot":false},"revision":7,
        "warnings":["field user_id is unknown and was ignored; known: "]})
    );
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({})),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"],
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call(json!({})), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DELETE FROM workspace_policy_defaults WHERE user_id='fictional-other-owner';
        DELETE FROM user_preferences WHERE user_id='fictional-other-owner' AND key='workspace_policy_revision';").unwrap();
    drop(db);
    let reply = primary_request(&transport, good, &call(json!({})), true);
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"],
        json!({"ok":true,"defaults":{
        "direct":true,"group":false,"channel":false,"unknown":false,"telegram_bot":false},"revision":0})
    );
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE workspace_policy_defaults RENAME TO old_workspace_policy_defaults;
        CREATE TABLE workspace_policy_defaults(user_id TEXT COLLATE NOCASE NOT NULL,conversation_kind TEXT NOT NULL,enabled INTEGER NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,conversation_kind));").unwrap();
    drop(db);
    let modified = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), modified);
}

#[test]
fn raw_secretary_job_detail_requires_actual_configured_service_owner_and_read() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let db = rusqlite::Connection::open(&path).unwrap();
    let sql = include_str!("../tests/fixtures/secretary_store_read.sql")
        .replace("fictional-owner", "fictional-configured-owner")
        .replace("fictional-foreign", "fictional-other-owner");
    db.execute_batch(&sql).unwrap();
    drop(db);
    let good = format!("Authorization: {AUTH}\r\n");
    let list = "/v1/workspace/secretary/deep-jobs";
    for target in [
        list,
        "/v1/workspace/secretary/deep-jobs?owner=fictional-other-owner",
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 403);
        assert_eq!(reply.body, json!({"error":"read_capability_disabled"}));
    }
    let base = "/v1/workspace/secretary/deep-jobs/";
    let own = format!("{base}secretary-{}", "a".repeat(32));
    let foreign = format!("{base}secretary-{}", "d".repeat(32));
    let malformed = format!("{base}bad?owner=fictional-other-owner");
    for target in [&own, &foreign, &malformed] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 403);
        assert_eq!(reply.body, json!({"error":"read_capability_disabled"}));
    }
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'",[]).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let reference: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/secretary_store_read_reference.json"
    ))
    .unwrap();
    for (target, key) in [
        (list, "accepted:100"),
        (
            "/v1/workspace/secretary/deep-jobs?status=accepted&limit=1",
            "accepted:1",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?status=accepted&status=&limit=%2B01&owner=",
            "accepted:1",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?status=completed&limit=2_0",
            "completed:20",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?status=running",
            "running:20",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?status=failed",
            "failed:20",
        ),
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, json!({"jobs":reference[key]}));
    }
    for (target, error) in [
        (
            "/v1/workspace/secretary/deep-jobs?owner=fictional-other-owner",
            "invalid secretary job query",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?limit=1&limit=2",
            "invalid secretary job query",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?status=bad&limit=101",
            "unsupported secretary job status",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?status=bad&limit=oops",
            "invalid literal for int() with base 10: 'oops'",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?limit=-1",
            "secretary job limit must be between 1 and 100",
        ),
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 400);
        assert_eq!(reply.body, json!({"error":error}));
    }
    let req = request(&transport, "POST", list, &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 403);
    let req = request(
        &transport,
        "GET",
        list,
        "Authorization: Bearer fictional-other\r\n",
    )
    .unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 503);
    for target in [
        own.clone(),
        format!("{own}?unused="),
        format!("{base}%73ecretary-{}", "a".repeat(32)),
    ] {
        let req = request(&transport, "GET", &target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, json!({"job":reference["get"]}));
    }
    let req = request(&transport, "GET", &foreign, &good).unwrap();
    let reply = transport.serve_received(req).unwrap();
    assert_eq!(reply.status, 404);
    assert_eq!(reply.body, json!({"error":"secretary job not found"}));
    for (target, error) in [
        (
            format!("{own}?owner=fictional-other-owner"),
            "invalid secretary job query",
        ),
        (
            format!("{base}%2573ecretary-{}", "a".repeat(32)),
            "invalid secretary job id",
        ),
        (
            format!("{base}secretary-{}", "A".repeat(32)),
            "invalid secretary job id",
        ),
    ] {
        let req = request(&transport, "GET", &target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 400);
        assert_eq!(reply.body, json!({"error":error}));
    }
    for headers in ["", "Authorization: Bearer fictional-other\r\n"] {
        let req = request(&transport, "GET", &own, headers).unwrap();
        assert_eq!(transport.serve_received(req).unwrap().status, 503);
    }
    let req = request(&transport, "POST", &own, &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 403);
    let f2 = Fixture::new();
    let (other, _) = fixture(&f2);
    let req = request(&transport, "GET", &own, &good).unwrap();
    assert_eq!(other.serve_received(req).unwrap().status, 403);
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn actual_primary_workspace_policy_evaluate_owner_alias_and_refusals() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own chat',1,'telegram:10','p1','direct'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign same id',99,'telegram:10','p2','direct'),
        ('fictional-configured-owner','foreign-only','foreign-only','route','telegram','Foreign only',99,'telegram:10','p3','direct');
        INSERT INTO phone_conversation_aliases(user_id,old_id,canonical_id) VALUES
        ('fictional-other-owner','old','same'),('fictional-configured-owner','old','foreign-only'),
        ('fictional-other-owner','chain','old');
        INSERT INTO workspace_chat_rules(user_id,conversation_id,action,reason,created_at,updated_at) VALUES
        ('fictional-configured-owner','same','ignore','Foreign rule',1,99);
        INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','workspace_policy_revision','7',1),('fictional-configured-owner','workspace_policy_revision','99',99);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.policy.evaluate","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"conversation_id":" old\u{1c} ","user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    let body = &reply.body["result"]["structuredContent"];
    assert_eq!(body["ok"], true);
    assert_eq!(body["chat"]["conversation_id"], "same");
    assert_eq!(body["chat"]["chat_name"], "Own chat");
    assert_eq!(body["chat"]["allowed"], true);
    assert_eq!(body["chat"]["policy_revision"], 7);
    assert_eq!(
        body["warnings"],
        json!(["field user_id is unknown and was ignored; known: conversation_id"])
    );
    assert!(!body.to_string().contains("Foreign"));
    for (id, error) in [
        (json!("foreign-only"), "conversation not found"),
        (json!("chain"), "conversation not found"),
        (
            json!(" "),
            "field conversation_id: expected a required value",
        ),
        (
            json!(null),
            "field conversation_id: expected a required value",
        ),
        (
            json!("x".repeat(129)),
            "conversation_id must be at most 128 characters",
        ),
    ] {
        let reply = primary_request(&transport, good, &call(json!({"conversation_id":id})), true);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.body["result"]["structuredContent"],
            json!({"ok":false,"error":error})
        );
    }
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({"conversation_id":"same"})),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"],
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(
            &transport,
            &headers,
            &call(json!({"conversation_id":"same"})),
            false,
        );
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE phone_conversation_aliases RENAME TO old_aliases;
        CREATE TABLE phone_conversation_aliases(user_id TEXT COLLATE NOCASE NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,PRIMARY KEY(user_id,old_id));").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"conversation_id":"same"})),
        true,
    );
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn actual_primary_workspace_policy_chat_list_scoped_filters_and_refusals() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own alpha',2,'telegram:10','p1','direct'),
        ('fictional-other-owner','own-beta','beta','route','sms','Own beta',1,'sms:10','p2','group'),
        ('fictional-other-owner','old-alias','old','route','telegram','Own alias',99,'telegram:10','p3','direct'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign same id',999,'telegram:10','p4','direct'),
        ('fictional-configured-owner','foreign-only','foreign-only','route','telegram','Foreign only',999,'telegram:10','p5','direct');
        INSERT INTO phone_conversation_aliases VALUES('fictional-other-owner','old-alias','same');
        INSERT INTO workspace_chat_rules(user_id,conversation_id,action,reason,created_at,updated_at) VALUES
        ('fictional-other-owner','own-beta','allow','Own rule',1,2),('fictional-configured-owner','same','ignore','Foreign rule',1,99);
        INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','workspace_policy_revision','7',1),('fictional-configured-owner','workspace_policy_revision','99',99);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.policy.chats.list","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    let body = &reply.body["result"]["structuredContent"];
    assert_eq!(body["revision"], 7);
    assert_eq!(body["chats"].as_array().unwrap().len(), 2);
    assert_eq!(body["chats"][0]["conversation_id"], "same");
    assert_eq!(body["chats"][0]["chat_name"], "Own alpha");
    assert_eq!(body["chats"][1]["conversation_id"], "own-beta");
    assert_eq!(body["chats"][1]["allowed"], true);
    assert!(body["chats"][0].get("policy_revision").is_none());
    assert_eq!(body["warnings"],json!(["field user_id is unknown and was ignored; known: source, account_ref, peer_id, conversation_kind, action, query, limit, offset"]));
    assert!(!body.to_string().contains("Foreign") && !body.to_string().contains("old-alias"));
    for (args, id) in [
        (
            json!({"query":"Own beta","action":"allow","limit":"1"}),
            "own-beta",
        ),
        (
            json!({"source":"telegram","account_ref":"telegram:10","peer_id":"p1"}),
            "same",
        ),
        (json!({"limit":1,"offset":1}), "own-beta"),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 200);
        let body = &reply.body["result"]["structuredContent"];
        assert_eq!(body["revision"], 7);
        assert_eq!(body["chats"].as_array().unwrap().len(), 1);
        assert_eq!(body["chats"][0]["conversation_id"], id);
    }
    let empty = primary_request(
        &transport,
        good,
        &call(json!({"account_ref":"foreign-nonexistent"})),
        true,
    );
    assert_eq!(
        empty.body["result"]["structuredContent"],
        json!({"ok":true,"chats":[],"revision":7})
    );
    for (args, error) in [
        (json!({"limit":0}), "limit must be between 1 and 200"),
        (json!({"limit":201}), "limit must be between 1 and 200"),
        (json!({"limit":null}), "limit must be between 1 and 200"),
        (json!({"offset":-1}), "offset must be between 0 and 100000"),
        (
            json!({"offset":100001}),
            "offset must be between 0 and 100000",
        ),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.body["result"]["structuredContent"],
            json!({"ok":false,"error":error})
        );
    }
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({})),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"],
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call(json!({})), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE workspace_chat_rules RENAME TO old_rules;
        CREATE TABLE workspace_chat_rules(user_id TEXT COLLATE NOCASE NOT NULL,conversation_id TEXT NOT NULL,action TEXT NOT NULL,reason TEXT NOT NULL DEFAULT '',created_at REAL NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,conversation_id));").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn raw_runtime_release_identity_uses_retained_startup_fact_without_readiness() {
    use std::os::unix::fs::PermissionsExt;
    let good = format!("Authorization: {AUTH}\r\n");
    let verified = json!({"schema_version":1,"commit":"a".repeat(40),"manifest_sha256":"b".repeat(64),"verified":true});
    let unverified =
        json!({"schema_version":1,"commit":null,"manifest_sha256":null,"verified":false});
    let source =
        json!({"schema_version":1,"commit":"a".repeat(40),"manifest_sha256":"b".repeat(64)});
    for (mode, valid, present, expected) in [
        (0o644, true, true, &verified),
        (0o600, true, true, &unverified),
        (0o644, false, true, &unverified),
        (0o644, true, false, &unverified),
    ] {
        let f = Fixture::new();
        let path = configured_fixture(&f, "raw-runtime.sqlite");
        let release = path.with_file_name("release.json");
        if present {
            fs::write(
                &release,
                if valid {
                    source.to_string()
                } else {
                    "malformed".to_owned()
                },
            )
            .unwrap();
            fs::set_permissions(&release, fs::Permissions::from_mode(mode)).unwrap();
        }
        let read = select_startup(|name| match name {
            "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
            "USERIO_RELEASE_FILE" => Some(release.as_os_str().to_owned()),
            "USERIO_AI_MODEL" | "USERIO_AI_IMAGE_MODEL" => None,
            _ => panic!("unexpected fictional selector"),
        })
        .unwrap();
        let auth = fictional_auth_startup("fictional-native-raw", "").unwrap();
        let runtime = fictional_pair(read, auth)
            .unwrap()
            .open_combined_read_runtime()
            .unwrap();
        let transport = NativeConfiguredMetadataTransport { runtime: TransportRuntime::Read(runtime) };
        let before = fs::read(&path).unwrap();
        // This fixture has read=false; release display is not resource read.
        for target in ["/v1/runtime", "/v1/runtime?owner=fictional-other-owner"] {
            let req = request(&transport, "GET", target, &good).unwrap();
            let reply = transport.serve_received(req).unwrap();
            assert_eq!(reply.status, 200);
            assert_eq!(&reply.body, expected);
        }
        for headers in ["", "Authorization: Bearer fictional-other\r\n"] {
            let req = request(&transport, "GET", "/v1/runtime", headers).unwrap();
            assert_eq!(transport.serve_received(req).unwrap().status, 503);
        }
        let req = request(&transport, "POST", "/v1/runtime", &good).unwrap();
        assert_eq!(transport.serve_received(req).unwrap().status, 403);
        for target in ["/v1/runtime/", "/v1/%72untime", "/readyz"] {
            let req = request(&transport, "GET", target, &good).unwrap();
            assert!(transport.serve_received(req).is_none());
        }
        let f2 = Fixture::new();
        let (other, _) = fixture(&f2);
        let req = request(&transport, "GET", "/v1/runtime", &good).unwrap();
        assert_eq!(other.serve_received(req).unwrap().status, 403);
        assert_eq!(
            transport.runtime.read().unwrap().dependency_state(),
            crate::read_startup_config::ReadDependencyState::Unverified
        );
        assert_eq!(fs::read(path).unwrap(), before);
    }
}

#[test]
fn actual_primary_inbox_bounded_owner_page_and_unresolved_reply_refusal() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own alpha',2,'telegram:10','p1'),
        ('fictional-other-owner','older','older','route','telegram','Own older',1,'telegram:10','p2'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign same id',999,'telegram:10','p4');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_reply_to,provider_read,seen_at) VALUES
        ('fictional-other-owner','telegram','new','same','sender','Own new',30,'',0,40),
        ('fictional-other-owner','telegram','old','older','sender','Own old',10,'',NULL,NULL),
        ('fictional-other-owner','telegram','seen','same','sender','Read content',50,'',1,NULL),
        ('fictional-configured-owner','telegram','new','same','foreign','Foreign content',999,'',0,NULL);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.inbox.list_new","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"channel":"telegram","user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"],
        json!({"ok":true,"messages":[
        {"source":"telegram","message_id":"new","sender":"sender","body":"Own new","received_at":30.0,"conversation_id":"same","identity_id":null},
        {"source":"telegram","message_id":"old","sender":"sender","body":"Own old","received_at":10.0,"conversation_id":"older","identity_id":null}
    ],"warnings":["field user_id is unknown and was ignored; known: limit, channel, ignored_chats"]})
    );
    for args in [
        json!({"limit":"1","ignored_chats":["same"]}),
        json!({"limit":0}),
        json!({"channel":"matrix"}),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.body["result"]["structuredContent"],
            json!({"ok":true,"messages":[]})
        );
    }
    for args in [json!({"limit":-1}), json!({"limit":101})] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 403);
        assert!(reply.body.get("result").is_none());
    }
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({})),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"],
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call(json!({})), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE messages SET provider_reply_to='existing-target' WHERE user_id='fictional-other-owner' AND message_id='new';").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"ignored_chats":["same"]})),
        true,
    );
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"]["messages"][0]["message_id"],
        "old"
    );
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn actual_primary_inbox_nonmax_reply_requires_exact_current_task_scope_schema() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/mcp_inbox_verified_reply_schema.sql"
    ))
    .unwrap();
    db.execute_batch(
        "CREATE TABLE message_attachments (
        user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
        idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,
        filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
        transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
        PRIMARY KEY(user_id,source,message_id,idx));",
    )
    .unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','scoped','own','route','telegram','Own scoped',2,'telegram:10','p1'),
        ('fictional-other-owner','orphan','orphan','route','telegram','Own orphan',1,'telegram:10','p2'),
        ('fictional-other-owner','max','max','route','max','Own max',1,'max:10','p3');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_reply_to,provider_read) VALUES
        ('fictional-other-owner','telegram','scoped-reply','scoped','sender','Own scoped reply',30,'target',0),
        ('fictional-other-owner','telegram','orphan-reply','orphan','sender','Own orphan reply',10,'target',0),
        ('fictional-other-owner','max','max-reply','max','sender','Own max reply',5,'target',0);
        INSERT INTO task_mandates(user_id,id,issuer_user_id,task_id,actor_id,account_ref,channel,recipient_ids_json,purpose,max_sends,version,policy_hash,created_at,expires_at) VALUES
        ('fictional-other-owner','m','fictional-other-owner','task','actor','telegram:10','telegram','[]','toy',1,2,'hash',1,99),
        ('fictional-configured-owner','m','fictional-configured-owner','foreign-task','foreign-actor','telegram:10','telegram','[]','toy',1,2,'hash',1,99);
        INSERT INTO task_mandate_operations VALUES
        ('fictional-other-owner','m','op',2,'op-hash','{}','prepared',1),
        ('fictional-configured-owner','m','op',2,'op-hash','{}','prepared',1);
        INSERT INTO task_contact_identity_bindings VALUES
        ('fictional-other-owner','bind','task','actor','proj','ns','rec','contact','telegram','telegram:10','p1','user','end','scoped','identity-hash',1),
        ('fictional-configured-owner','bind','foreign-task','foreign-actor','proj','ns','rec','contact','telegram','telegram:10','p2','user','end','orphan','identity-hash',1);
        INSERT INTO task_contact_qualifications(user_id,id,task_id,actor_id,project_id,catalog_namespace,catalog_record_id,catalog_contact_id,catalog_revision,contact_version,provider,account_ref,peer_id,peer_kind,endpoint_id,conversation_id,identity_binding_id,binding_hash,expires_at,created_at) VALUES
        ('fictional-other-owner','q','task','actor','proj','ns','rec','contact','rev','v','telegram','telegram:10','p1','user','end','scoped','bind','binding-hash',99,1),
        ('fictional-configured-owner','q','foreign-task','foreign-actor','proj','ns','rec','contact','rev','v','telegram','telegram:10','p2','user','end','orphan','bind','binding-hash',99,1);
        INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at) VALUES
        ('fictional-other-owner','d','scoped','toy','pending',1),
        ('fictional-configured-owner','d','orphan','toy','pending',1);
        INSERT INTO task_mandate_draft_claims VALUES
        ('fictional-other-owner','d','m','op','q','op-hash','binding-hash',1),
        ('fictional-configured-owner','d','m','op','q','op-hash','binding-hash',1);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.inbox.list_new","arguments":arguments}})
    };
    let reply = primary_request(&transport, good, &call(json!({"channel":"telegram"})), true);
    assert_eq!(reply.status, 200);
    let messages = &reply.body["result"]["structuredContent"]["messages"];
    assert_eq!(messages[0]["message_id"], "scoped-reply");
    assert_eq!(
        messages[0]["task_reply_association"],
        json!({"status":"unresolved","reason":"no_exact_replied_to_operation"})
    );
    assert_eq!(messages[1]["message_id"], "orphan-reply");
    assert_eq!(
        messages[1]["task_reply_association"],
        json!({"status":"denied","reason":"orphan_reply_target"})
    );
    assert!(!messages.to_string().contains("foreign"));
    let read = |id: &str| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.channels.read","arguments":{"message_id":id}}})
    };
    for message in messages.as_array().unwrap() {
        let id = message["message_id"].as_str().unwrap();
        let reply = primary_request(&transport, good, &read(id), true);
        assert_eq!(reply.status, 200);
        let selected = &reply.body["result"]["structuredContent"]["message"];
        assert_eq!(selected["message_id"], id);
        assert_eq!(
            selected["task_reply_association"],
            message["task_reply_association"]
        );
        assert!(!selected.to_string().contains("foreign"));
    }
    let unavailable = primary_request(&transport, good, &read("max-reply"), true);
    assert!(matches!(unavailable.status, 403 | 503));
    assert!(unavailable.body.get("result").is_none());

    let reply = primary_request(&transport, good, &call(json!({"channel":"max"})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    let refused = primary_request(
        &transport,
        &format!("Authorization: Bearer {linked}\r\n"),
        &call(json!({"channel":"telegram"})),
        false,
    );
    assert!(matches!(refused.status, 403 | 503));
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE task_mandate_draft_claims RENAME TO old_claims;
        CREATE TABLE task_mandate_draft_claims(user_id TEXT COLLATE NOCASE NOT NULL,draft_id TEXT NOT NULL,mandate_id TEXT NOT NULL,operation_id TEXT NOT NULL,qualification_id TEXT NOT NULL,operation_hash TEXT NOT NULL,binding_hash TEXT NOT NULL,created_at REAL NOT NULL,PRIMARY KEY(user_id,draft_id));").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({"channel":"telegram"})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    let refused = primary_request(&transport, good, &read("scoped-reply"), true);
    assert!(matches!(refused.status, 403 | 503));
    assert!(refused.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn actual_primary_inbox_max_exact_receipt_link_and_mirror_refusal() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/mcp_inbox_verified_reply_schema.sql"
    ))
    .unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/mcp_inbox_verified_max_rows.sql"
    ))
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.inbox.list_new","arguments":{"channel":"max"}}});
    let reply = primary_request(&transport, good, &call, true);
    assert_eq!(reply.status, 200);
    let body = &reply.body["result"]["structuredContent"];
    assert_eq!(body["messages"].as_array().unwrap().len(), 1);
    assert_eq!(body["messages"][0]["message_id"], "max:fixture|200:92002");
    assert_eq!(
        body["messages"][0]["task_reply_association"],
        json!({
        "status":"linked","reason":"exact_replied_to_operation","task_id":"task-max",
        "operation_id":"fixture-operation-0001","contact_id":"contact-max","source_namespace":"namespace-max",
        "source_id":"source-max","provider_message_id":"92001"})
    );
    assert!(!body.to_string().contains("foreign"));
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call, false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE messages SET body='mismatched mirror' WHERE user_id='fictional-other-owner' AND message_id='max:fixture|200:92001'").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call, true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    assert_eq!(fs::read(&path).unwrap(), changed);
    // Keep a valid canonical operation and exact full mirror, but exceed
    // the legacy hydrated body limit by exactly one Unicode codepoint.
    use sha2::{Digest, Sha256};
    let db = rusqlite::Connection::open(&path).unwrap();
    let owner = "fictional-other-owner";
    let long_body = "я".repeat(65_537);
    let operation_json: String = db
        .query_row(
            "SELECT operation_json FROM task_mandate_operations WHERE user_id=?1",
            [owner],
            |r| r.get(0),
        )
        .unwrap();
    let mut op: std::collections::BTreeMap<String, serde_json::Value> =
        serde_json::from_str(&operation_json).unwrap();
    op.insert(
        "content_sha256".into(),
        json!(format!("{:x}", Sha256::digest(long_body.as_bytes()))),
    );
    let canonical = serde_json::to_string(&op).unwrap();
    let digest = format!("{:x}", Sha256::digest(canonical.as_bytes()));
    db.execute(
        "UPDATE task_mandate_operations SET operation_json=?1,operation_hash=?2 WHERE user_id=?3",
        rusqlite::params![canonical, digest, owner],
    )
    .unwrap();
    db.execute(
        "UPDATE task_mandate_draft_claims SET operation_hash=?1 WHERE user_id=?2",
        rusqlite::params![digest, owner],
    )
    .unwrap();
    db.execute(
        "UPDATE drafts SET body=?1 WHERE user_id=?2",
        rusqlite::params![long_body, owner],
    )
    .unwrap();
    db.execute(
        "UPDATE messages SET body=?1 WHERE user_id=?2 AND message_id='max:fixture|200:92001'",
        rusqlite::params![long_body, owner],
    )
    .unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call, true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn actual_raw_context_wire_keeps_same_owned_snapshot_order_or_refuses() {
    use std::ffi::OsString;
    fn context_request<'a>(
        transport: &'a NativeConfiguredMetadataTransport,
        headers: &str,
    ) -> NativeConfiguredDispatchRequest<'a, 'static> {
        let parsed = request(transport, "GET", "/v1/preferences/context", headers).unwrap();
        NativeConfiguredDispatchRequest {
            transport: parsed.transport,
            request: RawDispatch::Metadata(parsed.head),
        }
    }
    let fixtures: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/owner_context_wire.json")).unwrap();
    let case = &fixtures[0];
    let f = Fixture::new();
    let path = configured_fixture(&f, "context-exact-wire.sqlite");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute(
        "INSERT INTO user_preferences VALUES (?1,'summary_cache_channels',?2,0)",
        rusqlite::params![
            "fictional-configured-owner",
            r#"{"z":true,"gmail":true,"я":false,"telegram":false,"a":true}"#
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO user_preferences VALUES (?1,'summary_cache_conversation_kinds',?2,0)",
        rusqlite::params![
            "fictional-configured-owner",
            r#"{"😀":true,"group":true,"escaped\u0020key":false,"direct":false}"#
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO user_preferences VALUES (?1,'summary_cache_channels',?2,0)",
        rusqlite::params!["fictional-other-owner", r#"{"foreign":true}"#],
    )
    .unwrap();
    drop(db);
    let read = select_startup(|name| match name {
        "USERIO_DB_PATH" => Some(path.as_os_str().to_owned()),
        "USERIO_RELEASE_FILE" => None,
        "USERIO_AI_MODEL" => Some(OsString::from(case["text_model"].as_str().unwrap())),
        "USERIO_AI_IMAGE_MODEL" => Some(OsString::from(case["image_model"].as_str().unwrap())),
        _ => panic!("unexpected fictional selector"),
    })
    .unwrap();
    let auth = fictional_auth_startup("fictional-native-raw", "").unwrap();
    let runtime = fictional_pair(read, auth)
        .unwrap()
        .open_combined_read_runtime()
        .unwrap();
    let transport = NativeConfiguredMetadataTransport { runtime: TransportRuntime::Read(runtime) };
    let good = format!("Authorization: {AUTH}\r\n");
    let before = fs::read(&path).unwrap();
    let wire = transport
        .serve_context_wire_received(context_request(&transport, &good))
        .unwrap();
    assert_eq!(wire, case["body"].as_str().unwrap().as_bytes());
    assert_eq!(fs::read(&path).unwrap(), before);
    for headers in ["", "Authorization: Bearer fictional-other\r\n"] {
        assert_eq!(
            transport
                .serve_context_wire_received(context_request(&transport, headers))
                .unwrap_err()
                .status,
            503
        );
    }
    let f2 = Fixture::new();
    let (other, _) = fixture(&f2);
    assert_eq!(
        other
            .serve_context_wire_received(context_request(&transport, &good))
            .unwrap_err()
            .status,
        403
    );
    for raw in [r#"{"z":true,"\u007a":false}"#, r#"{"z":null}"#, "{"] {
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute("UPDATE user_preferences SET value=?1 WHERE user_id='fictional-configured-owner' AND key='summary_cache_channels'",[raw]).unwrap();
        drop(db);
        let before = fs::read(&path).unwrap();
        let refusal = transport
            .serve_context_wire_received(context_request(&transport, &good))
            .unwrap_err();
        assert_eq!(refusal.status, 500);
        assert_eq!(
            refusal.body,
            json!({"error":"context preferences unavailable"})
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}

#[test]
fn actual_primary_workspace_poll_owner_cursor_head_and_body_limit() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own chat',2,'telegram:10','p1','direct'),
        ('fictional-other-owner','excluded','excluded','route','telegram','Excluded chat',1,'telegram:10','p2','direct'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign chat',999,'telegram:10','p3','direct');
        INSERT INTO workspace_exclusions(user_id,conversation_id,source,reason,created_at,updated_at) VALUES
        ('fictional-other-owner','excluded','telegram','excluded',1,1);
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at) VALUES
        ('fictional-other-owner','telegram','one','same','sender','Own one',1),
        ('fictional-other-owner','telegram','three','same','sender','Own three',3),
        ('fictional-other-owner','telegram','hidden','excluded','sender','Hidden',5),
        ('fictional-configured-owner','telegram','one','same','foreign','Foreign',99);
        INSERT INTO workspace_events(seq,user_id,source,message_id,conversation_id,eligible) VALUES
        (1,'fictional-other-owner','telegram','one','same',1),
        (3,'fictional-other-owner','telegram','three','same',1),
        (5,'fictional-other-owner','telegram','hidden','excluded',1),
        (99,'fictional-configured-owner','telegram','one','same',1);").unwrap();
    db.execute(
        "UPDATE messages SET body=?1 WHERE user_id='fictional-other-owner' AND message_id='one'",
        ["я".repeat(4097)],
    )
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.poll","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"after":"0","limit":"1","user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    let body = &reply.body["result"]["structuredContent"];
    assert_eq!(body["schema"], "universal.workspace-events.v1");
    assert_eq!(body["cursor"], 1);
    assert_eq!(body["head"], 5);
    assert_eq!(body["events"].as_array().unwrap().len(), 1);
    assert_eq!(body["events"][0]["body"], "я".repeat(4096));
    assert_eq!(body["events"][0]["body_truncated"], true);
    assert_eq!(body["events"][0]["conversation_id"], "same");
    assert_eq!(
        body["warnings"],
        json!(["field user_id is unknown and was ignored; known: after, limit"])
    );
    let reply = primary_request(&transport, good, &call(json!({"after":1})), true);
    assert_eq!(reply.status, 200);
    let body = &reply.body["result"]["structuredContent"];
    assert_eq!(body["cursor"], 3);
    assert_eq!(body["head"], 5);
    assert_eq!(body["events"].as_array().unwrap().len(), 1);
    assert_eq!(body["events"][0]["body"], "Own three");
    assert!(body["events"][0].get("body_truncated").is_none());
    let reply = primary_request(&transport, good, &call(json!({"after":3})), true);
    assert_eq!(
        reply.body["result"]["structuredContent"],
        json!({"ok":true,"schema":"universal.workspace-events.v1","events":[],"cursor":3,"head":5})
    );
    for (args, error) in [
        (
            json!({"after":-1}),
            "workspace cursor must be a non-negative integer",
        ),
        (
            json!({"after":null}),
            "workspace cursor must be a non-negative integer",
        ),
        (
            json!({"limit":0}),
            "workspace limit must be between 1 and 100",
        ),
        (
            json!({"limit":101}),
            "workspace limit must be between 1 and 100",
        ),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.body["result"]["structuredContent"],
            json!({"ok":false,"error":error})
        );
    }
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({})),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"],
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call(json!({})), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE workspace_events RENAME TO old_workspace_events;
        CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT COLLATE NOCASE NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,eligible INTEGER NOT NULL DEFAULT 0,reconciled INTEGER NOT NULL DEFAULT 0,UNIQUE(user_id,source,message_id));").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn actual_primary_unread_resource_is_plain_owner_read_not_tool_association() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own chat',2,'telegram:10','p1'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign chat',999,'telegram:10','p2');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_reply_to,provider_read) VALUES
        ('fictional-other-owner','telegram','one','same','sender','Own unread reply',1,'unverified-target',0),
        ('fictional-other-owner','telegram','seen','same','sender','Read content',2,'',1),
        ('fictional-configured-owner','telegram','one','same','foreign','Foreign content',999,'',0);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |uri: &str| json!({"jsonrpc":"2.0","id":9,"method":"resources/read","params":{"uri":uri,"user_id":"fictional-configured-owner"}});
    let reply = primary_request(&transport, good, &call("userio://inbox/unread"), true);
    assert_eq!(reply.status, 200);
    let content = &reply.body["result"]["contents"][0];
    assert_eq!(content["uri"], "userio://inbox/unread");
    assert_eq!(content["mimeType"], "application/json");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(content["text"].as_str().unwrap()).unwrap(),
        json!({"messages":[
            {"source":"telegram","message_id":"one","sender":"sender","body":"Own unread reply","received_at":1.0,"conversation_id":"same","identity_id":null}
        ]})
    );
    assert!(reply.body["result"]["structuredContent"].is_null());
    let modern=primary_request(&transport,&format!("{good}MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: resources/read\r\nMcp-Name: userio://inbox/unread\r\nContent-Type: application/json\r\n"),&call("userio://inbox/unread"),true);
    assert_eq!(modern.status, 200);
    assert_eq!(modern.body["result"]["resultType"], "complete");
    assert_eq!(
        modern.body["result"]["contents"],
        reply.body["result"]["contents"]
    );
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call("userio://inbox/unread"),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["error"],
        json!({"code":-32003,"message":"read capability disabled"})
    );
    assert!(disabled.body.get("result").is_none());
    for uri in [
        "userio://accounts",
        "userio://conversations/",
        "userio://inbox/unread/",
        "USERIO://inbox/unread",
    ] {
        let reply = primary_request(&transport, good, &call(uri), true);
        assert_eq!(reply.status, 403);
        assert!(reply.body.get("result").is_none());
    }
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call("userio://inbox/unread"), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    drop(transport);
}

#[test]
fn actual_primary_recent_conversations_resource_keeps_owner_and_plain_row_shape() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own chat',2,'telegram:10','p1'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign chat',999,'telegram:10','p2'),
        ('fictional-configured-owner','foreign-only','other','route','telegram','Foreign only',999,'telegram:10','p3');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_read) VALUES
        ('fictional-other-owner','telegram','one','same','sender','Own preview',1,0),
        ('fictional-configured-owner','telegram','one','same','foreign','Foreign content',999,0);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |uri: &str| json!({"jsonrpc":"2.0","id":9,"method":"resources/read","params":{"uri":uri,"user_id":"fictional-configured-owner","limit":1}});
    let reply = primary_request(&transport, good, &call("userio://conversations"), true);
    assert_eq!(reply.status, 200);
    let content = &reply.body["result"]["contents"][0];
    assert_eq!(content["uri"], "userio://conversations");
    assert_eq!(content["mimeType"], "application/json");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(content["text"].as_str().unwrap()).unwrap(),
        json!({"conversations":[{"id":"same","source":"telegram","sender":"Own chat",
            "identity_id":null,"updated_at":2.0,"account_ref":"telegram:10","peer_id":"p1",
            "preview":"Own preview","last_at":1.0,"unread_count":1,"unread_source":"local_mirror",
            "unread_observed_at":null,"display_name":"Own chat","account_last_at":1.0}]})
    );
    let modern=primary_request(&transport,&format!("{good}MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: resources/read\r\nMcp-Name: userio://conversations\r\nContent-Type: application/json\r\n"),&call("userio://conversations"),true);
    assert_eq!(modern.status, 200);
    assert_eq!(modern.body["result"]["resultType"], "complete");
    assert_eq!(
        modern.body["result"]["contents"],
        reply.body["result"]["contents"]
    );
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call("userio://conversations"),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["error"],
        json!({"code":-32003,"message":"read capability disabled"})
    );
    assert!(disabled.body.get("result").is_none());
    for uri in [
        "userio://conversations/",
        "userio://conversations/same",
        "USERIO://conversations",
    ] {
        let reply = primary_request(&transport, good, &call(uri), true);
        assert_eq!(reply.status, 403);
        assert!(reply.body.get("result").is_none());
    }
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call("userio://conversations"), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn configured_workspace_claim_log_get_uses_verified_owner_and_exact_legacy_body() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE workspace_claims (
            user_id TEXT NOT NULL,event_seq INTEGER NOT NULL,
            worker_id TEXT NOT NULL,lease_token_hash TEXT NOT NULL,
            status TEXT NOT NULL,lease_expires_at REAL NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 1,claimed_at REAL NOT NULL,
            updated_at REAL NOT NULL,completed_at REAL,last_error TEXT,
            PRIMARY KEY(user_id,event_seq));
         CREATE INDEX workspace_claims_user_status_idx ON workspace_claims(user_id,status,lease_expires_at,event_seq);
         CREATE TABLE workspace_claim_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,event_seq INTEGER NOT NULL,
            worker_id TEXT NOT NULL,action TEXT NOT NULL,at REAL NOT NULL,detail TEXT);
         CREATE INDEX workspace_claim_log_event_idx ON workspace_claim_log(user_id,event_seq,id);
         INSERT INTO workspace_claims VALUES
          ('fictional-configured-owner',1000,'own-worker','never-output','claimed',50.5,2,1.25,9.5,NULL,NULL),
          ('fictional-other-owner',1000,'foreign-worker','never-output','completed',99,1,1,9,10,'foreign error'),
          ('fictional-other-owner',1001,'foreign-only','never-output','completed',99,1,1,9,10,NULL);
         INSERT INTO workspace_claim_log VALUES
          (5,'fictional-configured-owner',1000,'own-worker','renew',9.5,NULL),
          (1,'fictional-configured-owner',1000,'own-worker','claim',1.25,'own detail'),
          (3,'fictional-other-owner',1000,'foreign-worker','complete',10,'foreign detail'),
          (9,'fictional-configured-owner',1001,'orphan','fail',4,'orphan detail');"
    ).unwrap();
    drop(db);
    let good = format!("Authorization: {AUTH}\r\n");
    let get = |target: &str, headers: &str| {
        transport.serve_received(request(&transport, "GET", target, headers).unwrap()).unwrap()
    };
    let own = "/v1/workspace/claims/1000";
    assert_eq!(get(own, &good).status,403);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'", []).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let reply = get("/v1/workspace/claims//+1_000//?user_id=fictional-other-owner", &good);
    assert_eq!(reply.status,200);
    assert_eq!(reply.body,json!({
        "claim":{"event_seq":1000,"worker_id":"own-worker","status":"claimed","lease_expires_at":50.5,"attempts":2,"claimed_at":1.25,"updated_at":9.5,"completed_at":null,"last_error":null},
        "log":[
            {"id":1,"event_seq":1000,"worker_id":"own-worker","action":"claim","at":1.25,"detail":"own detail"},
            {"id":5,"event_seq":1000,"worker_id":"own-worker","action":"renew","at":9.5,"detail":null}]
    }));
    let missing = get("/v1/workspace/claims/1001", &good);
    assert_eq!((missing.status, missing.body), (404, json!({"error":"'workspace claim not found'"})));
    assert_eq!(get("/v1/workspace/claims/0", &good).status,400);
    assert_eq!(get("/v1/workspace/claims/1/2", &good).status,404);
    assert_eq!(get(own,"Authorization: Bearer fictional-other\r\n").status,503);
    assert_eq!(transport.serve_received(request(&transport,"POST",own,&good).unwrap()).unwrap().status,403);
    drop(transport);
    assert_eq!(fs::read(path).unwrap(),before);
}

#[test]
fn actual_primary_profile_share_list_preserves_full_profile_metadata_scope() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.profile_share.list","arguments":{"user_id":"fictional-configured-owner"}}});
    let before = fs::read(&path).unwrap();
    // Legacy lazily creates these tables; the readonly receiver never creates.
    let absent = primary_request(&transport, good, &call, true);
    assert_eq!(absent.status, 503);
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE profile_shares
        (id TEXT PRIMARY KEY, owner_id TEXT NOT NULL, grantee_id TEXT NOT NULL,
         account_ref TEXT NOT NULL, folder_id INTEGER NOT NULL, peers TEXT NOT NULL,
         created_at REAL NOT NULL, revoked_at REAL);
        INSERT INTO profile_shares VALUES
        ('incoming','third','fictional-other-owner','telegram:1',2,'never-return-incoming-peers',1,NULL),
        ('outgoing-revoked','fictional-other-owner','third','telegram:2',3,'never-return-revoked-peers',2,3),
        ('foreign','fictional-configured-owner','third','telegram:3',4,'never-return-foreign-peers',3,NULL),
        ('case-mismatch','FICTIONAL-OTHER-OWNER','third','telegram:4',5,'never-return-case-peers',4,NULL);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call, true);
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"],
        json!({
            "ok":true,"shares":[
                {"id":"incoming","owner_id":"third","grantee_id":"fictional-other-owner",
                "account_ref":"telegram:1","folder_id":2,"revoked_at":null},
                {"id":"outgoing-revoked","owner_id":"fictional-other-owner","grantee_id":"third",
                "account_ref":"telegram:2","folder_id":3,"revoked_at":3.0}
            ],"warnings":["field user_id is unknown and was ignored; known: "]
        })
    );
    assert!(!reply.body.to_string().contains("never-return"));
    // Legacy full-profile metadata list is independent of the read capability;
    // this principal may read only their own grant metadata, no peer contents.
    let own_disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\nSec-Fetch-Site: same-origin\r\n",
        &call,
        true,
    );
    assert_eq!(own_disabled.status, 200);
    assert_eq!(
        own_disabled.body["result"]["structuredContent"]["shares"],
        json!([
            {"id":"foreign","owner_id":"fictional-configured-owner","grantee_id":"third",
            "account_ref":"telegram:3","folder_id":4,"revoked_at":null}
        ])
    );
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call, false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    // A changed schema cannot be used to reinterpret owner/grantee equality.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "ALTER TABLE profile_shares RENAME TO old_shares;
       CREATE TABLE profile_shares (id TEXT PRIMARY KEY, owner_id TEXT NOT NULL COLLATE NOCASE,
         grantee_id TEXT NOT NULL, account_ref TEXT NOT NULL, folder_id INTEGER NOT NULL,
         peers TEXT NOT NULL, created_at REAL NOT NULL, revoked_at REAL);
       INSERT INTO profile_shares SELECT * FROM old_shares;",
    )
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let changed = primary_request(&transport, good, &call, true);
    assert_eq!(changed.status, 503);
    assert!(changed.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn configured_inbox_get_plain_page_channel_alias_and_owner_guard() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-configured-owner','email','own-mail','route','gmail:fixture','Own mail',2,'gmail:fixture','p1'),
        ('fictional-configured-owner','matrix','own-matrix','route','matrix:fixture','Own matrix',3,'matrix:fixture','p2'),
        ('fictional-configured-owner','bulk','own-bulk','route','telegram','Own bulk',100,'telegram:10','p3'),
        ('fictional-other-owner','email','foreign-mail','route','gmail:fixture','Foreign mail',999,'gmail:fixture','p4');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_reply_to,provider_read) VALUES
        ('fictional-configured-owner','gmail:fixture','mail','email','sender','Own mail unread reply',1,'unverified-target',0),
        ('fictional-configured-owner','gmail:fixture','seen','email','sender','Read content',2,'',1),
        ('fictional-configured-owner','matrix:fixture','matrix','matrix','sender','Own Matrix',3,'',0),
        ('fictional-other-owner','gmail:fixture','mail','email','foreign','Foreign content',999,'',0);
        WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<51)
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_read)
        SELECT 'fictional-configured-owner','telegram','bulk-'||n,'bulk','sender','Bulk',n+10,0 FROM seq;").unwrap();
    drop(db);
    let good = format!("Authorization: {AUTH}\r\n");
    let get = |target: &str, headers: &str| {
        transport.serve_received(request(&transport, "GET", target, headers).unwrap()).unwrap()
    };
    assert_eq!(get("/v1/inbox?channel=mail", &good).status,403);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'", []).unwrap();
    drop(db);
    let before=fs::read(&path).unwrap();
    let default = get("/v1/inbox?limit=1",&good);
    assert_eq!(default.status,200);
    let page=default.body["messages"].as_array().unwrap();
    assert_eq!(page.len(),50);
    assert_eq!(page[0]["message_id"],"bulk-51");
    assert_eq!(page[49]["message_id"],"bulk-2");
    assert_eq!(default.body.as_object().unwrap().len(),1);
    let expected=json!({"messages":[{"source":"gmail:fixture","message_id":"mail","sender":"sender","body":"Own mail unread reply","received_at":1.0,"conversation_id":"email","identity_id":null}]});
    for target in ["/v1/inbox?channel=mail","/v1/inbox?channel=email","/v1/inbox?channel=gmail",
        "/v1/inbox?channel=&channel=gmail&channel=telegram&user_id=fictional-other-owner"] {
        let reply=get(target,&good);
        assert_eq!((reply.status,reply.body),(200,expected.clone()));
    }
    assert_eq!(get("/v1/inbox?channel=matrix",&good).body["messages"][0]["message_id"],"matrix");
    for target in ["/v1/inbox?channel=+gmail+","/v1/inbox?channel=MAIL","/v1/inbox?channel=legacy:unknown"] {
        assert_eq!(get(target,&good).body,json!({"messages":[]}));
    }
    assert_eq!(get("/v1/inbox","Authorization: Bearer fictional-other\r\n").status,503);
    assert_eq!(transport.serve_received(request(&transport,"POST","/v1/inbox",&good).unwrap()).unwrap().status,403);
    drop(transport);
    assert_eq!(fs::read(path).unwrap(),before);
}

#[test]
fn configured_source_cursor_get_exact_scope_with_legacy_metadata_gate() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-configured-owner','email','own-mail','route','gmail:fixture','Own mail',2,'gmail:fixture','p1'),
        ('fictional-configured-owner','bulk','own-bulk','route','telegram','Own bulk',100,'telegram:10','p3'),
        ('fictional-other-owner','email','foreign-mail','route','gmail:fixture','Foreign mail',999,'gmail:fixture','p4');
        INSERT INTO user_preferences VALUES
        ('fictional-configured-owner','source_cursor:mail','own-cursor',0),
        ('fictional-configured-owner','source_cursor:gmail','',0),
        ('fictional-configured-owner','source_cursor:foo+bar','plus-cursor',0),
        ('fictional-other-owner','source_cursor:mail','foreign-cursor',0);
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,direction,deleted_at,provider_read) VALUES
        ('fictional-configured-owner','telegram','own-unread','email','sender','Own mail body',1,'incoming',NULL,0),
        ('fictional-configured-owner','gmail:fixture','own-read','email','sender','Read content',2,'incoming',NULL,1),
        ('fictional-configured-owner','gmail:fixture','own-deleted','email','sender','Deleted content',3,'incoming',4,0),
        ('fictional-configured-owner','gmail:fixture','own-outgoing','email','sender','Outgoing content',4,'outgoing',NULL,0),
        ('fictional-other-owner','gmail:fixture','foreign-id','email','foreign','Foreign content',999,'incoming',NULL,0);
        WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<501)
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_read)
        SELECT 'fictional-configured-owner','telegram','bulk-'||n,'bulk','sender','Bulk',n+10,0 FROM seq;").unwrap();
    drop(db);
    let good = format!("Authorization: {AUTH}\r\n");
    let get = |target: &str, headers: &str| {
        transport.serve_received(request(&transport, "GET", target, headers).unwrap()).unwrap()
    };
    let before=fs::read(&path).unwrap();
    let ids=json!(["own-outgoing","own-deleted","own-read","own-unread"]);
    // The existing ordinary source-cursor metadata route is owner-authenticated,
    // but unlike inbox it has no local read/send flag. The retained authority
    // must not become a resource-read grant.
    let reply=get("/v1/source-cursors/%20mail%20?user_id=fictional-other-owner",&good);
    assert_eq!((reply.status,reply.body),(200,json!({"source":"mail","cursor":"own-cursor","recent_message_ids":ids})));
    let reply=get("/v1/source-cursors/%67mail",&good);
    assert_eq!((reply.status,reply.body),(200,json!({"source":"gmail","cursor":"","recent_message_ids":ids})));
    let reply=get("/v1/source-cursors/foo+bar",&good);
    assert_eq!((reply.status,reply.body),(200,json!({"source":"foo+bar","cursor":"plus-cursor","recent_message_ids":[]})));
    let reply=get("/v1/source-cursors/telegram",&good);
    let page=reply.body["recent_message_ids"].as_array().unwrap();
    assert_eq!((reply.status,page.len()),(200,500));
    assert_eq!(page[0],"bulk-501");
    assert_eq!(page[499],"bulk-2");
    let reply=get("/v1/source-cursors/%20",&good);
    assert_eq!((reply.status,reply.body),(400,json!({"error":"source is required"})));
    assert_eq!(get("/v1/source-cursors/mail","Authorization: Bearer fictional-other\r\n").status,503);
    assert_eq!(transport.serve_received(request(&transport,"POST","/v1/source-cursors/mail",&good).unwrap()).unwrap().status,403);
    assert_eq!(fs::read(&path).unwrap(),before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE messages RENAME TO original_messages;
        CREATE TABLE messages(user_id TEXT COLLATE NOCASE,source TEXT,message_id TEXT);").unwrap();
    drop(db);
    let malformed = fs::read(&path).unwrap();
    assert_eq!(get("/v1/source-cursors/mail", &good).status,503);
    assert_eq!(fs::read(&path).unwrap(),malformed);
    drop(transport);
}

#[test]
fn actual_primary_channels_read_plain_stored_message_and_refusal() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE message_attachments (
        user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
        idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,
        filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
        transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
        PRIMARY KEY(user_id,source,message_id,idx));
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','same','own','route','sms','Own chat',2,'sms:10','p1'),
        ('fictional-configured-owner','same','foreign','route','sms','Foreign chat',999,'sms:10','p2');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_reply_to,provider_thread_id,provider_read,direction) VALUES
        ('fictional-other-owner','sms','one','same','sender','Own inbound',1,'','',0,'incoming'),
        ('fictional-other-owner','sms','out','same','sender','Own outbound',2,'opaque','thread',1,'outgoing'),
        ('fictional-configured-owner','sms','one','same','foreign','Foreign content',999,'','',0,'incoming'),
        ('fictional-configured-owner','sms','foreign-only','same','foreign','Foreign only',999,'','',0,'incoming'),
        ('fictional-other-owner','sms','reply','same','sender','Unresolved reply',3,'unverified-target','',0,'incoming'),
        ('fictional-other-owner','sms','attachment','same','sender','With attachment',4,'','',0,'outgoing'),
        ('fictional-other-owner','sms','ambiguous','same','sender','One source',5,'','',0,'outgoing'),
        ('fictional-other-owner','vk','ambiguous','same','sender','Another source',6,'','',0,'outgoing');
        INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename)
            VALUES('fictional-other-owner','sms','attachment',0,'image','image/png','not-read'),
                  ('fictional-configured-owner','sms','one',0,'image','image/png','foreign-not-read');").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |args: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.channels.read","arguments":args}})
    };
    let read = primary_request(
        &transport,
        good,
        &call(
            json!({"channel":"sms","message_id":" one ","include_images":"false","owner":"fictional-configured-owner"}),
        ),
        true,
    );
    assert_eq!(read.status, 200);
    assert_eq!(
        read.body["result"]["structuredContent"],
        json!({"ok":true,"message":{
        "source":"sms","message_id":"one","conversation_id":"same","sender":"sender","body":"Own inbound",
        "direction":"incoming","received_at":1.0,"seen_at":null,"edited_at":null,"provider_read":0,
        "provider_reply_to":"","provider_thread_id":""},"media_delivery":[],
        "warnings":["field owner is unknown and was ignored; known: channel, chat_id, message_id, before_id, history_limit, ignored_chats, include_images"]})
    );
    let outbound = primary_request(&transport, good, &call(json!({"message_id":"out"})), true);
    assert_eq!(outbound.status, 200);
    assert_eq!(
        outbound.body["result"]["structuredContent"]["message"]["body"],
        "Own outbound"
    );
    assert_eq!(
        outbound.body["result"]["structuredContent"]["message"]["provider_reply_to"],
        "opaque"
    );
    for (args, error) in [
        (json!({"message_id":"foreign-only"}), "message not found"),
        (
            json!({"message_id":"ambiguous"}),
            "message_id is ambiguous; provide channel",
        ),
        (
            json!({"message_id":"one","ignored_chats":[" same "]}),
            "chat not found",
        ),
        (
            json!({"message_id":"one","chat_id":"same"}),
            "provide exactly one of chat_id or message_id",
        ),
        (
            json!({"message_id":"one","include_images":null}),
            "include_images must be a boolean",
        ),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.body["result"]["structuredContent"],
            json!({"ok":false,"error":error})
        );
    }
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({"message_id":"one"})),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"],
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    for args in [
        json!({"message_id":"reply"}),
        json!({"message_id":"attachment"}),
        json!({"channel":"telegram","message_id":"one"}),
        json!({"channel":"max","message_id":"one"}),
        json!({"chat_id":"same"}),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(
            &transport,
            &headers,
            &call(json!({"message_id":"one"})),
            false,
        );
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn actual_primary_channels_read_attachment_metadata_opt_out_and_audio_only() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE message_attachments(
        user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
        idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,
        filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
        transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
        PRIMARY KEY(user_id,source,message_id,idx));
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','same','own','route','sms','Own chat',2,'sms:10','p1'),
        ('fictional-configured-owner','same','foreign','route','sms','Foreign chat',999,'sms:10','p2');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at) VALUES
        ('fictional-other-owner','sms','media','same','sender','Own media transcript',1),
        ('fictional-other-owner','sms','audio','same','sender','Own audio',2),
        ('fictional-configured-owner','sms','media','same','foreign','Foreign media',999);
        INSERT INTO message_attachments VALUES
        ('fictional-other-owner','sms','media',0,'Photo','image/png; a=b','image.png',42,'fixture-src','fixture-image','fixture-ref',NULL,NULL,NULL,NULL),
        ('fictional-other-owner','sms','media',1,'voice','audio/ogg','audio.ogg',17,NULL,NULL,NULL,' Own transcript ',NULL,'fixture-model','fixture-media-id'),
        ('fictional-other-owner','sms','media',2,'file','application/pdf','file.pdf',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL),
        ('fictional-other-owner','sms','audio',0,'','AUDIO/OGG','not-transcribed.ogg',NULL,NULL,NULL,NULL,'   ','queued',NULL,NULL),
        ('fictional-configured-owner','sms','media',0,'photo','image/png','foreign-do-not-read',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |args: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.channels.read","arguments":args}})
    };
    let opted = primary_request(
        &transport,
        good,
        &call(json!({"message_id":"media","include_images":false})),
        true,
    );
    assert_eq!(opted.status, 200);
    let result = &opted.body["result"]["structuredContent"];
    assert_eq!(
        result["message"]["attachments"],
        json!([
            {"idx":0,"kind":"Photo","content_type":"image/png; a=b","filename":"image.png","size":42,"src":"fixture-src",
             "attachment_id":"fixture-image","provider_ref":"fixture-ref","transcript":null,"transcription_status":null,"transcription_model":null},
            {"idx":1,"kind":"voice","content_type":"audio/ogg","filename":"audio.ogg","size":17,"src":null,
             "attachment_id":null,"provider_ref":null,"transcript":" Own transcript ","transcription_status":null,
             "transcription_model":"fixture-model","provider_media_id":"fixture-media-id"},
            {"idx":2,"kind":"file","content_type":"application/pdf","filename":"file.pdf","size":null,"src":null,
             "attachment_id":null,"provider_ref":null,"transcript":null,"transcription_status":null,"transcription_model":null}
        ])
    );
    assert_eq!(
        result["media_delivery"],
        json!([
            {"message_id":"media","attachment_idx":1,"kind":"voice","file_ref":"sms:media","transcription_status":"completed",
             "transcript_available":true,"transcript_in_message_body":true,"audio_bytes_included":false,"ai_input":"transcript_only",
             "delivery_note":"В модель передан текст транскрипции; аудио не отправлено."},
            {"message_id":"media","attachment_idx":0,"kind":"photo","file_ref":"sms:media","image_included":false,
             "opted_out":true,"reason":"caller_opted_out"}
        ])
    );
    assert_eq!(opted.body["result"]["content"].as_array().unwrap().len(), 1);
    assert!(!opted.body.to_string().contains("foreign-do-not-read"));
    let audio = primary_request(&transport, good, &call(json!({"message_id":"audio"})), true);
    assert_eq!(audio.status, 200);
    assert_eq!(
        audio.body["result"]["structuredContent"]["media_delivery"],
        json!([
            {"message_id":"audio","attachment_idx":0,"kind":"audio","file_ref":"sms:audio","transcription_status":"queued",
             "transcript_available":false,"transcript_in_message_body":false,"audio_bytes_included":false,
             "ai_input":"audio_not_sent_and_not_transcribed","delivery_note":"Аудио не отправлено модели; транскрипции нет."}
        ])
    );
    let image = primary_request(&transport, good, &call(json!({"message_id":"media"})), true);
    assert!(matches!(image.status, 403 | 503));
    assert!(image.body.get("result").is_none());
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(
            &transport,
            &headers,
            &call(json!({"message_id":"media","include_images":false})),
            false,
        );
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn configured_automatic_preflight_get_exact_reason_precedence_and_owner_refusal() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE INDEX workspace_events_user_seq_idx ON workspace_events(user_id,seq);
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
        ('fictional-configured-owner','allow','allow','route','telegram','sender',1,'telegram:10','normal','direct'),
        ('fictional-configured-owner','bot','bot','route','telegram','sender',1,'telegram:10','normal','direct'),
        ('fictional-configured-owner','chatgpt','chatgpt','route','chatgpt:fixture','sender',1,'chatgpt:fixture','normal','direct'),
        ('fictional-configured-owner','auto','auto','route','telegram','sender',1,'telegram:10','8810909089','direct'),
        ('fictional-configured-owner','read','read','route','telegram','sender',1,'telegram:10','normal','direct'),
        ('fictional-configured-owner','deleted','deleted','route','telegram','sender',1,'telegram:10','normal','direct'),
        ('fictional-configured-owner','replied','replied','route','telegram','sender',1,'telegram:10','normal','direct'),
        ('fictional-configured-owner','policy','policy','route','telegram','sender',1,'telegram:10','normal','direct'),
        ('fictional-configured-owner','not-eligible','not-eligible','route','telegram','sender',1,'telegram:10','normal','direct'),
        ('fictional-other-owner','foreign','foreign','route','telegram','foreign',1,'telegram:10','normal','direct');
        INSERT INTO workspace_policy_defaults(user_id,conversation_kind,enabled,updated_at)
        VALUES ('fictional-configured-owner','direct',1,0);
        INSERT INTO workspace_chat_rules(user_id,conversation_id,action,reason,created_at,updated_at)
        VALUES ('fictional-configured-owner','policy','ignore','fixture',0,0);
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,direction,sender_is_bot,provider_read,deleted_at) VALUES
        ('fictional-configured-owner','telegram','allow','allow','sender','opaque',1,'incoming',0,0,NULL),
        ('fictional-configured-owner','telegram','bot','bot','sender','opaque',1,'incoming',1,1,NULL),
        ('fictional-configured-owner','chatgpt:fixture','cg','chatgpt','sender','opaque',1,'incoming',0,0,NULL),
        ('fictional-configured-owner','telegram','auto','auto','sender','opaque',1,'incoming',0,0,NULL),
        ('fictional-configured-owner','telegram','read','read','sender','opaque',1,'incoming',0,1,NULL),
        ('fictional-configured-owner','telegram','deleted','deleted','sender','opaque',1,'incoming',0,1,2),
        ('fictional-configured-owner','telegram','replied-in','replied','sender','opaque',1,'incoming',0,0,NULL),
        ('fictional-configured-owner','telegram','replied-out','replied','sender','opaque',2,'outgoing',0,0,NULL),
        ('fictional-configured-owner','telegram','policy','policy','sender','opaque',1,'incoming',0,0,NULL),
        ('fictional-configured-owner','telegram','no-eligible','not-eligible','sender','opaque',1,'incoming',0,0,NULL),
        ('fictional-other-owner','telegram','foreign','foreign','foreign','opaque',1,'incoming',0,0,NULL);
        INSERT INTO workspace_events(seq,user_id,source,message_id,conversation_id,eligible,reconciled) VALUES
        (1,'fictional-configured-owner','telegram','allow','allow',1,0),
        (2,'fictional-configured-owner','telegram','bot','bot',1,0),
        (3,'fictional-configured-owner','chatgpt:fixture','cg','chatgpt',1,0),
        (4,'fictional-configured-owner','telegram','auto','auto',1,0),
        (5,'fictional-configured-owner','telegram','read','read',1,0),
        (6,'fictional-configured-owner','telegram','deleted','deleted',1,0),
        (7,'fictional-configured-owner','telegram','replied-in','replied',1,0),
        (8,'fictional-configured-owner','telegram','policy','policy',1,0),
        (9,'fictional-configured-owner','telegram','no-eligible','not-eligible',0,0),
        (10,'fictional-other-owner','telegram','foreign','foreign',1,0);").unwrap();
    drop(db);
    let good = format!("Authorization: {AUTH}\r\n");
    let get = |target: &str, headers: &str| {
        transport.serve_received(request(&transport, "GET", target, headers).unwrap()).unwrap()
    };
    let route="/v1/workspace/preflight/1";
    assert_eq!(get(route,&good).body,json!({"error":"service account with read capability required"}));
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'", []).unwrap();
    db.execute("UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='automatic_ai_paused'", []).unwrap();
    drop(db);
    let before=fs::read(&path).unwrap();
    for (event,reason) in [(1,""),(2,"automated_source"),(3,"automated_source"),(4,"automated_source"),(5,"already_read"),(6,"source_deleted"),(7,"owner_already_replied"),(8,"workspace_policy_denied"),(9,"workspace_policy_denied")] {
        let reply=get(&format!("/v1/workspace/preflight/{event}?user_id=fictional-other-owner"),&good);
        assert_eq!((reply.status,reply.body),(200,json!({"needed":reason.is_empty(),"reason":reason,"event_seq":event})));
    }
    assert_eq!(get("/v1/workspace/preflight/10",&good).status,503);
    assert_eq!(get("/v1/workspace/preflight/1/",&good).status,400);
    assert_eq!(get(route,"Authorization: Bearer fictional-other\r\n").status,503);
    assert_eq!(transport.serve_received(request(&transport,"POST",route,&good).unwrap()).unwrap().status,403);
    assert_eq!(fs::read(&path).unwrap(),before);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='automatic_ai_paused'", []).unwrap();
    drop(db);
    assert_eq!(get("/v1/workspace/preflight/2",&good).body,json!({"needed":false,"reason":"automatic_ai_paused","event_seq":2}));
    drop(transport);
}

#[test]
fn actual_primary_automatic_claim_read_gate_and_no_writer_refusal() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT OR REPLACE INTO user_preferences VALUES('fictional-other-owner','capability:read','1',0),('fictional-other-owner','capability:send','0',0),('fictional-configured-owner','capability:read','0',0),('fictional-configured-owner','capability:send','1',0);").unwrap();
    drop(db);
    let request=|args:serde_json::Value|json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.workspace.claim","arguments":args}});
    let call=request(json!({"worker_id":"worker"}));
    let before=fs::read(&path).unwrap();
    let direct=primary_request(&transport,"Authorization: Bearer fixture-primary-full\r\n",&call,true);
    assert_eq!(direct.status,503);
    assert_eq!(direct.body,json!({"error":"primary MCP writer unavailable"}));
    let configured=primary_request(&transport,&format!("Authorization: {AUTH}\r\n"),&call,true);
    assert_eq!(configured.status,200);
    assert_eq!(configured.body["result"]["structuredContent"],json!({"ok":false,"error":"read_capability_disabled"}));
    let readonly=primary_request(&transport,"Authorization: Bearer fixture-primary-readonly\r\n",&call,false);
    assert!(matches!(readonly.status,403|503));assert!(readonly.body.get("result").is_none());
    let invalid=primary_request(&transport,"Authorization: Bearer fixture-primary-full\r\n",&request(json!({"worker_id":"worker","automatic":false})),true);
    assert_eq!(invalid.status,400);
    for name in ["userio.workspace.renew","userio.workspace.complete","userio.workspace.fail"] {
        let call=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":name,"arguments":{"event_seq":7,"worker_id":"worker","lease_token":"ucl_fixture"}}});
        let direct=primary_request(&transport,"Authorization: Bearer fixture-primary-full\r\n",&call,true);
        assert_eq!(direct.status,503);
        let configured=primary_request(&transport,&format!("Authorization: {AUTH}\r\n"),&call,true);
        assert_eq!(configured.status,200);
        assert_eq!(configured.body["result"]["structuredContent"],json!({"ok":false,"error":"read_capability_disabled"}));
        let readonly=primary_request(&transport,"Authorization: Bearer fixture-primary-readonly\r\n",&call,false);
        assert!(matches!(readonly.status,403|503));
    }
    assert_eq!(fs::read(&path).unwrap(),before);
}

#[test]
fn actual_direct_rest_inbox_first_raw_channel_exact_owner() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own alpha',2,'telegram:10','p1'),
        ('fictional-other-owner','max','own-max','route','max','Other own source',1,'max:10','p2'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign same id',999,'telegram:10','p4');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_reply_to,provider_read,seen_at) VALUES
        ('fictional-other-owner','telegram','new','same','sender','Own new',30,'',0,40),
        ('fictional-other-owner','telegram','older','same','sender','Own older',20,'',NULL,NULL),
        ('fictional-other-owner','max','max','max','sender','Other source',10,'',NULL,NULL),
        ('fictional-other-owner','telegram','seen','same','sender','Read content',50,'',1,NULL),
        ('fictional-configured-owner','telegram','new','same','foreign','Foreign content',999,'',0,NULL);").unwrap();
    drop(db);
    let before=fs::read(&path).unwrap();
    let TransportRuntime::Read(runtime)=&transport.runtime else{panic!("fixture reader")};
    let (runtime,policy)=runtime.retained_pair();
    let headers=[("Authorization","Bearer fixture-primary-full"),("Host","127.0.0.1:8123")];
    let reply=runtime.serve_stage_raw_request(policy,"GET","/v1/inbox?channel=telegram&channel=max&limit=1",&headers);
    assert_eq!(reply.status,200);
    assert_eq!(reply.body["messages"].as_array().unwrap().len(),2);
    assert_eq!(reply.body["messages"][0]["body"],"Own new");
    assert!(reply.body.get("ok").is_none());
    let upper=runtime.serve_stage_raw_request(policy,"GET","/v1/inbox?channel=Telegram",&headers);
    assert_eq!(upper.status,200);
    assert_eq!(upper.body,json!({"messages":[]}));
    let disabled=runtime.serve_stage_raw_request(policy,"GET","/v1/inbox",&[("Authorization",AUTH),("Host","127.0.0.1:8123")]);
    assert_eq!(disabled.status,403);
    assert_eq!(fs::read(&path).unwrap(),before);
}

#[test]
fn actual_direct_rest_auto_reply_rules_personal_only_no_read_gate() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let mut db=rusqlite::Connection::open(&path).unwrap();
    let tx=db.transaction().unwrap();
    crate::auto_reply_schema::stage_auto_reply_schema(&tx).unwrap();
    tx.execute_batch("INSERT OR REPLACE INTO user_preferences VALUES('fictional-other-owner','capability:read','0',0),('fictional-configured-owner','capability:read','1',0);INSERT INTO auto_reply_rules VALUES('fictional-other-owner','own-b','chat','keyword','hello','','reply',1,0,2,1,1),('fictional-other-owner','own-a','chat','regex','x','','reply2',0,1,1,1,1),('fictional-configured-owner','foreign','chat','keyword','private','','foreign reply',1,0,1,1,1);").unwrap();
    tx.commit().unwrap();drop(db);
    let before=fs::read(&path).unwrap();
    let TransportRuntime::Read(runtime)=&transport.runtime else{panic!("fixture reader")};
    let (runtime,policy)=runtime.retained_pair();
    let headers=[("Authorization","Bearer fixture-primary-full"),("Host","127.0.0.1:8123")];
    let reply=runtime.serve_stage_raw_request(policy,"GET","/v1/auto-replies",&headers);
    assert_eq!(reply.status,200);
    assert_eq!(reply.body["rules"].as_array().unwrap().len(),2);
    assert_eq!(reply.body["rules"][0]["id"],"own-a");
    assert_eq!(reply.body["rules"][1]["id"],"own-b");
    assert_eq!(reply.body["capabilities"]["chatgpt_live"],false);
    assert!(!reply.body.to_string().contains("foreign reply"));
    let service=runtime.serve_stage_raw_request(policy,"GET","/v1/auto-replies",&[("Authorization",AUTH),("Host","127.0.0.1:8123")]);
    assert_eq!(service.status,403);
    assert_eq!(service.body,json!({"error":"personal_login_required"}));
    assert_eq!(fs::read(&path).unwrap(),before);
}

#[test]
fn raw_primary_exact_combined_search_has_real_coverage_and_no_partial_attachment_success() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','capability:read','1',0),('fictional-other-owner','capability:download','1',0)
        ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;").unwrap();
    db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read';
      CREATE TABLE user_search_settings(user_id TEXT PRIMARY KEY, qdrant_url TEXT NOT NULL DEFAULT '',qdrant_collection TEXT NOT NULL DEFAULT '',embedding_url TEXT NOT NULL DEFAULT '',embedding_model TEXT NOT NULL DEFAULT '',dimensions INTEGER NOT NULL DEFAULT 2048);
      ALTER TABLE user_search_settings ADD COLUMN enabled TEXT DEFAULT '0';
      ALTER TABLE user_search_settings ADD COLUMN qdrant_token TEXT DEFAULT '';
      ALTER TABLE user_search_settings ADD COLUMN embedding_token TEXT DEFAULT '';
      ALTER TABLE user_search_settings ADD COLUMN priority_conversations TEXT DEFAULT '';
      ALTER TABLE user_search_settings ADD COLUMN limits_json TEXT DEFAULT '{}';
      CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT,conversation_id TEXT,kind TEXT,message_rowid INTEGER UNIQUE,text TEXT);
      CREATE VIRTUAL TABLE search_fts USING fts5(text,tokenize='trigram');
      CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
      CREATE TABLE attachment_search_text(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,idx INTEGER NOT NULL,text TEXT NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));
      CREATE VIRTUAL TABLE attachment_search_fts USING fts5(text,content='attachment_search_text',content_rowid='rowid',tokenize='trigram');
      INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
        ('fictional-configured-owner','search-chat','k','route','telegram','fixture sender',1,'telegram:fixture','42','direct'),('fictional-other-owner','foreign-search','f','route','telegram','foreign sender',1,'telegram:foreign','43','direct');
      INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,sender,received_at) VALUES
        (10,'fictional-configured-owner','telegram','owned-hit','search-chat','alpha beta','fixture sender',1),
        (11,'fictional-configured-owner','telegram','attachment-hit','search-chat','different text','fixture sender',2),
        (12,'fictional-other-owner','telegram','foreign-hit','foreign-search','alpha beta','foreign sender',3);
      INSERT INTO search_documents VALUES(100,'fictional-configured-owner','search-chat','message',10,'alpha beta'),(101,'fictional-configured-owner','search-chat','message',11,'different text'),(102,'fictional-other-owner','foreign-search','message',12,'alpha beta');
      INSERT INTO search_fts(rowid,text) VALUES(100,'alpha beta'),(101,'different text'),(102,'alpha beta');
      INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename) VALUES('fictional-configured-owner','telegram','attachment-hit',0,'document','','fixture');
      INSERT INTO attachment_search_text VALUES('fictional-configured-owner','telegram','attachment-hit',0,'omega attachment');
      INSERT INTO attachment_search_fts(rowid,text) SELECT rowid,text FROM attachment_search_text;").unwrap();
    drop(db);
    let headers = format!("Authorization: {AUTH}\r\n");
    let search = |q: &str| json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.channels.search","arguments":{"scope":"message","mode":"text","match_type":"exact","query":q}}});
    let reply = primary_request(&transport, &headers, &search("alpha beta"), true);
    assert_eq!(reply.status, 200);
    let payload = &reply.body["result"]["structuredContent"];
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["results"].as_array().unwrap().len(), 1);
    assert_eq!(payload["results"][0]["message_id"], "owned-hit");
    assert_eq!(payload["coverage"]["text"]["messages"], 2);
    assert_eq!(payload["coverage"]["text"]["conversations"], 1);
    assert_eq!(payload["next_offset"], 1);
    assert_eq!(payload["mode_used"], "text");
    assert_eq!(payload["scope"],"message");
    assert_eq!(payload["semantic"]["available"], false);
    let rest=|target:&str|transport.serve_received(request(&transport,"GET",target,&headers).unwrap()).unwrap();
    let settings=rest("/v1/search/settings");
    assert_eq!(settings.status,200);assert_eq!(settings.body,json!({"enabled":false,"qdrant_url":"","qdrant_collection":"","embedding_url":"","embedding_model":"","dimensions":0,"priority_conversations":[],"has_qdrant_key":false,"has_embedding_key":false,"limits":{}}));
    let index=rest("/v1/search/index");
    assert_eq!(index.status,200);assert_eq!(index.body["text"],json!({"messages":2,"conversations":1,"exact":true}));assert_eq!(index.body["semantic"],json!({"available":false,"reason":"not_configured","enabled":false,"collection":"","model":""}));assert_eq!(index.body["scope"],json!({"conversation_ids":[]}));assert_eq!(index.body["text_only"],true);
    let exact=rest("/v1/search?q=alpha+beta&scope=message&mode=text&match_type=exact");
    assert_eq!(exact.status,200);assert_eq!(exact.body["scope"],"message");
    assert_eq!(exact.body["results"][0]["message_id"],"owned-hit");
    assert_eq!(exact.body["results"][0]["analysis_policy"]["conversation_id"],"search-chat");
    assert_eq!(exact.body["coverage"]["text"]["messages"],2);
    assert_eq!(exact.body["semantic"],json!({"available":false,"reason":"not_requested"}));
    let hybrid=rest("/v1/search?q=alpha+beta&scope=message&mode=hybrid&match_type=exact");
    assert_eq!(hybrid.status,200);assert_eq!(hybrid.body["mode_used"],"text");
    assert_eq!(hybrid.body["semantic"],json!({"available":false,"reason":"not_configured"}));
    assert_eq!(rest("/v1/search?q=omega+attachment&scope=message&mode=text&match_type=exact").status,503);
    assert_eq!(rest("/v1/search?q=alpha+beta&scope=message&mode=text&match_type=all&limit=1").status,200);
    let all=rest("/v1/search?q=alpha+beta&scope=message&mode=text&match_type=all&limit=10");
    assert_eq!(all.status,200);assert_eq!(all.body["results"][0]["message_id"],"owned-hit");
    let fuzzy=rest("/v1/search?q=alphx+beta&scope=message&mode=text&match_type=fuzzy");
    assert_eq!(fuzzy.status,200);assert_eq!(fuzzy.body["results"][0]["message_id"],"owned-hit");
    assert_eq!(fuzzy.body["results"][0]["match_type"],"fuzzy");
    assert_eq!(fuzzy.body["results"][0]["score"],0.5);
    assert!(fuzzy.body["results"].as_array().unwrap().iter().all(|row|row["message_id"]!="foreign-hit"));
    let empty=rest("/v1/search?scope=message&mode=hybrid&match_type=exact");
    assert_eq!(empty.status,200);assert_eq!(empty.body["mode_used"],"none");assert_eq!(empty.body["results"],json!([]));
    let TransportRuntime::Read(runtime)=&transport.runtime else{panic!("fixture reader")};
    let (runtime,policy)=runtime.retained_pair();
    let own=runtime.serve_stage_raw_request(policy,"GET","/v1/search?q=alpha+beta&scope=message&mode=text&match_type=exact",&[("Authorization","Bearer fixture-primary-full"),("Host","127.0.0.1:8123")]);
    assert_eq!(own.status,200);assert_eq!(own.body["results"][0]["message_id"],"foreign-hit");
    assert_eq!(
        primary_request(&transport, &headers, &search("omega attachment"), true).status,
        503
    );
    let mut hybrid = search("alpha beta");
    hybrid["params"]["arguments"]["mode"] = json!("hybrid");
    let fallback = primary_request(&transport, &headers, &hybrid, true);
    assert_eq!(fallback.status,200);
    let fallback=&fallback.body["result"]["structuredContent"];
    assert_eq!(fallback["results"][0]["message_id"],"owned-hit");
    assert_eq!(fallback["mode_used"],"text");
    assert_eq!(fallback["semantic"],json!({"available":false,"reason":"not_configured"}));
    let mut all = hybrid.clone();
    all["params"]["arguments"]["match_type"] = json!("all");
    all["params"]["arguments"]["limit"] = json!(1);
    let full = primary_request(&transport, &headers, &all, true);
    assert_eq!(full.status,200);
    assert_eq!(full.body["result"]["structuredContent"]["results"][0]["match_type"],"exact");
    let mut ignored=all.clone();
    ignored["params"]["arguments"]["ignored_chats"]=json!(["search-chat"]);
    let ignored=primary_request(&transport,&headers,&ignored,true);
    assert_eq!(ignored.status,200);
    assert_eq!(ignored.body["result"]["structuredContent"]["results"],json!([]));
    assert_eq!(ignored.body["result"]["structuredContent"]["next_offset"],0);
    all["params"]["arguments"]["limit"] = json!(10);
    assert_eq!(primary_request(&transport,&headers,&all,true).status,503);
    let mut fuzzy = search("alpha beta");
    fuzzy["params"]["arguments"]["match_type"] = json!("fuzzy");
    assert_eq!(primary_request(&transport,&headers,&fuzzy,true).status,503);
    // Actual configured semantic coverage is still not implemented by this route.
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO user_search_settings(user_id,qdrant_url,qdrant_collection,embedding_url,embedding_model)
      VALUES('fictional-configured-owner','https://fixture.invalid','fixture','https://fixture.invalid','fixture-model');").unwrap();
    drop(db);
    assert_eq!(primary_request(&transport,&headers,&hybrid,true).status,503);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DELETE FROM user_search_settings WHERE user_id='fictional-configured-owner';").unwrap();
    drop(db);
    // Stored full tokens use their own verified principal, never the configured owner.
    let stored = "Authorization: Bearer fixture-primary-full\r\n";
    let same_owner = "Authorization: Bearer fixture-primary-read-disabled\r\n";
    let restricted = "Authorization: Bearer fixture-primary-readonly\r\n";
    let direct = primary_request(&transport, stored, &search("alpha beta"), true);
    assert_eq!(direct.status, 200);
    let direct = &direct.body["result"]["structuredContent"];
    assert_eq!(direct["results"].as_array().unwrap().len(), 1);
    assert_eq!(direct["results"][0]["message_id"], "foreign-hit");
    assert_eq!(direct["coverage"]["text"]["messages"], 1);
    let same = primary_request(&transport, same_owner, &search("alpha beta"), true);
    assert_eq!(same.status, 200);
    let same = &same.body["result"]["structuredContent"];
    assert_eq!(same["results"][0]["message_id"],"owned-hit");
    assert_eq!(same["coverage"]["text"]["messages"],2);
    assert!(same["coverage"]["text"]["age_seconds"].as_u64().is_some());
    assert_ne!(primary_request(&transport, restricted, &search("alpha beta"), true).body["result"]["structuredContent"]["ok"],true);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:download';
       UPDATE api_tokens SET revoked_at=1 WHERE id='direct';").unwrap();
    drop(db);
    let refusal = primary_request(&transport, &headers, &search("alpha beta"), true);
    assert_ne!(refusal.body["result"]["structuredContent"]["ok"], true);
    assert_ne!(primary_request(&transport, same_owner, &search("alpha beta"), true).body["result"]["structuredContent"]["ok"], true);
    assert_ne!(primary_request(&transport, stored, &search("alpha beta"), true).body["result"]["structuredContent"]["ok"], true);
}


#[test]
fn actual_direct_rest_secretary_exact_role_owner_and_read_gate() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE IF NOT EXISTS phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
      CREATE TABLE IF NOT EXISTS workspace_events(seq INTEGER PRIMARY KEY,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER);
      UPDATE users SET role='owner' WHERE id='fictional-other-owner';
      INSERT OR REPLACE INTO user_preferences VALUES('fictional-other-owner','capability:read','1',0);
      INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','own-secretary','own-secretary','route','telegram','Own alpha',2,'telegram:10','p1'),
        ('fictional-configured-owner','private-secretary','foreign-secretary','route','telegram','Foreign',999,'telegram:10','p4');").unwrap();
    drop(db);
    let before=fs::read(&path).unwrap();
    let TransportRuntime::Read(runtime)=&transport.runtime else{panic!("fixture reader")};
    let (runtime,policy)=runtime.retained_pair();
    let headers=[("Authorization","Bearer fixture-primary-full"),("Host","127.0.0.1:8123")];
    let route="/v1/conversations/own-secretary/secretary";
    let reply=runtime.serve_stage_raw_request(policy,"GET",route,&headers);
    assert_eq!(reply.status,200);
    assert_eq!(reply.body["conversation"]["id"],"own-secretary");
    assert_eq!(reply.body["triage"],serde_json::Value::Null);
    assert_eq!(reply.body["deep"],serde_json::Value::Null);
    assert_eq!(reply.body["summary"],"");
    assert_eq!(reply.body["owner_messages_after_current"],json!([]));
    let missing=runtime.serve_stage_raw_request(policy,"GET","/v1/conversations/private-secretary/secretary",&headers);
    assert_eq!(missing.status,404);
    assert_eq!(fs::read(&path).unwrap(),before);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE IF NOT EXISTS conversation_summaries(user_id TEXT,conversation_id TEXT,summary TEXT,through_message_rowid INTEGER,through_message_id TEXT,summarized_message_count INTEGER,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE IF NOT EXISTS workspace_triage(user_id TEXT,event_seq INTEGER,request_id TEXT,status TEXT,attempts INTEGER,send_state TEXT,result_json TEXT,draft_ids_json TEXT,last_error TEXT,selected_draft_id TEXT,send_receipt TEXT,feedback_label TEXT,feedback_actor TEXT,feedback_at REAL);
      CREATE TABLE IF NOT EXISTS conversation_secretary_jobs(user_id TEXT,job_id TEXT,conversation_id TEXT,event_seq INTEGER,triage_request_id TEXT,actor TEXT,source TEXT,account_ref TEXT,peer_id TEXT,message_id TEXT,attempt INTEGER,status TEXT,created_at REAL,updated_at REAL,parent_job_id TEXT,session_id TEXT,session_url TEXT,result_text TEXT,last_error TEXT,worker_id TEXT);
      CREATE TABLE IF NOT EXISTS drafts(user_id TEXT,id TEXT,body TEXT,status TEXT,outbox_receipt TEXT);
      INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,direction) VALUES
        ('fictional-other-owner','telegram','secret-in','own-secretary','sender','Own inbound',30,'incoming'),
        ('fictional-other-owner','telegram','secret-out','own-secretary','owner','Own reply',40,'outgoing'),
        ('fictional-configured-owner','telegram','secret-out','private-secretary','foreign','Foreign reply',999,'outgoing');
      INSERT INTO workspace_events(seq,user_id,source,message_id,conversation_id,eligible,reconciled)
        VALUES(701,'fictional-other-owner','telegram','secret-in','own-secretary',1,0);
      INSERT INTO workspace_triage(user_id,event_seq,request_id,status,attempts,send_state,result_json,draft_ids_json)
        VALUES('fictional-other-owner',701,'request','completed',1,'none','{\"importance\":0.84}','[]');").unwrap();
    let populated=runtime.serve_stage_raw_request(policy,"GET",route,&headers);
    assert_eq!(populated.status,200);
    assert_eq!(populated.body["conversation"]["event_seq"],701);
    assert_eq!(populated.body["triage"]["triage"]["importance"],0.84);
    assert_eq!(populated.body["owner_messages_after_current"],json!([{"message_id":"secret-out","body":"Own reply","received_at":40.0,"direction":"outgoing"}]));
    assert!(!populated.body.to_string().contains("Foreign reply"));
    db.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='fictional-other-owner' AND key='capability:read'").unwrap();
    let denied=runtime.serve_stage_raw_request(policy,"GET",route,&headers);
    assert_eq!(denied.status,403);
    assert_eq!(denied.body,json!({"error":"read_capability_disabled"}));
    db.execute_batch("UPDATE users SET role='user' WHERE id='fictional-other-owner'").unwrap();
    let denied=runtime.serve_stage_raw_request(policy,"GET",route,&headers);
    assert_eq!(denied.status,403);
    assert_eq!(denied.body,json!({"error":"owner required"}));
}

#[test]
fn raw_primary_literal_contact_resolution_uses_exact_owned_enabled_account() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','capability:read','1',0),('fictional-other-owner','capability:send','0',0)
        ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
        INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
          ('fictional-other-owner','sms:fixture','sms','fixture sms',1,0,'fixture-only-reference',1),
          ('fictional-other-owner','whatsapp:fixture','whatsapp','fixture wa',1,0,'fixture-only-reference',1),
          ('fictional-other-owner','matrix:fixture','matrix','fixture matrix',1,0,'fixture-only-reference',1),
          ('fictional-other-owner','sms:disabled','sms','disabled',1,1,'fixture-only-reference',0),
          ('fictional-other-owner','telegram:fixture','telegram','fixture live',1,1,'fixture-only-reference',1),
          ('fictional-configured-owner','sms:foreign','sms','foreign',1,1,'fixture-only-reference',1);").unwrap();
    drop(db);
    let full="Authorization: Bearer fixture-primary-full\r\n";
    let resolve=|account:&str,identifier:&str,headers:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.contacts.resolve",
            "arguments":{"account_ref":account,"identifier":identifier}}});
        primary_request(&transport,headers,&body,true)
    };
    let sms=resolve("sms:fixture","8 (999) 000-00-00",full);
    assert_eq!(sms.status,200);
    let sms=&sms.body["result"]["structuredContent"];
    assert_eq!(sms["peer"],json!({"provider":"sms","account_ref":"sms:fixture","channel":"sms","peer_id":"+79990000000",
        "display_name":"+79990000000","route_id":"sms","peer_kind":"direct","identifier":"8 (999) 000-00-00"}));
    assert!(!sms.to_string().contains("fixture-only-reference"));
    let wa=resolve("whatsapp:fixture","+7 (999) 000-00-00",full);
    assert_eq!(wa.body["result"]["structuredContent"]["peer"]["peer_id"],"79990000000");
    assert_eq!(wa.body["result"]["structuredContent"]["peer"]["route_id"],"whatsapp-reply");
    let matrix=resolve("matrix:fixture","!room:fixture.invalid",full);
    assert_eq!(matrix.body["result"]["structuredContent"]["peer"],json!({"provider":"matrix","account_ref":"matrix:fixture",
        "channel":"matrix:fixture","peer_id":"!room:fixture.invalid","display_name":"!room:fixture.invalid",
        "route_id":"matrix-read-only","peer_kind":"group","identifier":"!room:fixture.invalid"}));
    for (account,identifier,code) in [
        ("sms:foreign","+79990000000","contact_account_not_found"),
        ("sms:disabled","+79990000000","contact_account_disabled"),
        ("sms:fixture","123","contact_phone_required"),
        ("matrix:fixture","@not-room:fixture.invalid","contact_matrix_room_id_required"),
    ] {
        let reply=resolve(account,identifier,full);
        assert_eq!(reply.status,200);
        assert_eq!(reply.body["result"]["structuredContent"]["code"],code);
        assert_eq!(reply.body["result"]["structuredContent"]["ok"],false);
    }
    assert_eq!(resolve("telegram:fixture","@fixture",full).status,503);
    assert_ne!(resolve("sms:fixture","+79990000000","Authorization: Bearer fixture-primary-readonly\r\n").body["result"]["structuredContent"]["ok"],true);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='fictional-other-owner' AND key='capability:read'").unwrap();
    drop(db);
    assert_eq!(resolve("sms:fixture","+79990000000",full).body["result"]["structuredContent"]["error"],"read_capability_disabled");
}

#[test]
fn actual_spa_exact_conversation_search_prioritizes_contact_and_keeps_scope(){
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE IF NOT EXISTS contact_names(user_id TEXT COLLATE NOCASE NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,name TEXT NOT NULL,is_explicit INTEGER NOT NULL,PRIMARY KEY(user_id,source,sender));
      CREATE TABLE IF NOT EXISTS search_profiles(user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,username TEXT NOT NULL DEFAULT '',first_name TEXT NOT NULL DEFAULT '',last_name TEXT NOT NULL DEFAULT '',phone TEXT NOT NULL DEFAULT '',PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,kind TEXT NOT NULL,message_rowid INTEGER UNIQUE,text TEXT NOT NULL);
      CREATE VIRTUAL TABLE search_fts USING fts5(text,content='search_documents',content_rowid='id',tokenize='trigram');
      CREATE TABLE attachment_search_text(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,idx INTEGER NOT NULL,text TEXT NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));
      CREATE VIRTUAL TABLE attachment_search_fts USING fts5(text,content='attachment_search_text',content_rowid='rowid',tokenize='trigram');
      INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES('fictional-other-owner','capability:read','1',0),('fictional-other-owner','capability:download','1',0) ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
      INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
        ('fictional-other-owner','contact-chat','contact-k','route','telegram','sender alpha',5,'telegram:fixture','42','direct'),('fictional-other-owner','message-chat','message-k','route','telegram','sender beta',100,'telegram:fixture','43','direct'),('fictional-configured-owner','foreign-search','f','route','telegram','foreign sender',999,'telegram:foreign','44','direct');
      INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,sender,received_at,seen_at) VALUES
        (10,'fictional-other-owner','telegram','contact-old','contact-chat','alpha test','sender alpha',1,NULL),
        (11,'fictional-other-owner','telegram','contact-latest','contact-chat','latest body','sender alpha',5,5),
        (12,'fictional-other-owner','telegram','message-hit','message-chat','alpha test','sender beta',100,NULL),
        (13,'fictional-configured-owner','telegram','foreign-hit','foreign-search','alpha test','foreign sender',999,NULL);
      INSERT INTO contact_names VALUES('fictional-other-owner','telegram','sender alpha','Explicit Alpha',1);
      INSERT INTO search_documents VALUES(100,'fictional-other-owner','contact-chat','contact',NULL,'alpha test'),(101,'fictional-other-owner','contact-chat','message',10,'alpha test'),(102,'fictional-other-owner','contact-chat','message',11,'latest body'),(103,'fictional-other-owner','message-chat','message',12,'alpha test'),(104,'fictional-configured-owner','foreign-search','message',13,'alpha test');
      INSERT INTO search_fts(rowid,text) SELECT id,text FROM search_documents;").unwrap();
    drop(db);
    let before=fs::read(&path).unwrap();
    let TransportRuntime::Read(runtime)=&transport.runtime else{panic!("fixture reader")};
    let (runtime,policy)=runtime.retained_pair();
    let headers=[("Authorization","Bearer fixture-primary-full"),("Host","127.0.0.1:8123")];
    let search=|path:&str|runtime.serve_stage_raw_request(policy,"GET",path,&headers);
    let exact=search("/v1/search?q=alpha+test&match_type=exact&limit=1&source=telegram&account_ref=telegram%3Afixture");
    assert_eq!(exact.status,200);assert_eq!(exact.body["scope"],"conversation");
    let hit=&exact.body["results"][0];
    assert_eq!(hit["id"],"contact-chat");assert_eq!(hit["display_name"],"Explicit Alpha");
    assert_eq!(hit["preview"],"latest body");assert_eq!(hit["match_message_id"],"contact-latest");
    assert_eq!(hit["match_field"],"contact");assert_eq!(hit["match_type"],"exact");assert_eq!(hit["unread_count"],1);
    assert_eq!(hit["analysis_policy"]["conversation_id"],"contact-chat");
    let next=search("/v1/search?q=alpha+test&match_type=exact&limit=1&offset=1");
    assert_eq!(next.status,200);assert_eq!(next.body["results"][0]["id"],"message-chat");
    assert_eq!(next.body["results"][0]["match_message_id"],"message-hit");
    let filtered=search("/v1/search?q=alpha+test&match_type=exact&limit=1&conversation_ids=message-chat");
    assert_eq!(filtered.body,json!({"results":[],"scope":"conversation"}));
    assert_eq!(search("/v1/search?q=alpha+test&match_type=fuzzy").body,json!({"results":[],"scope":"conversation"}));
    let fuzzy=search("/v1/search?q=alpga+test&match_type=fuzzy&limit=1");
    assert_eq!(fuzzy.status,200);assert_eq!(fuzzy.body["results"][0]["id"],"contact-chat");
    assert_eq!(fuzzy.body["results"][0]["match_type"],"fuzzy");
    assert_eq!(fuzzy.body["results"][0]["match_field"],"contact");
    assert_eq!(fuzzy.body["results"][0]["match_message_id"],"contact-latest");
    let fuzzy_next=search("/v1/search?q=alpga+test&match_type=fuzzy&limit=1&offset=1");
    assert_eq!(fuzzy_next.status,200);assert_eq!(fuzzy_next.body["results"][0]["id"],"message-chat");
    let all=search("/v1/search?q=alpha+test&match_type=all&limit=10");
    assert_eq!(all.status,200);assert_eq!(all.body["results"].as_array().unwrap().len(),2);
    assert_eq!(search("/v1/search?q=alpha+test&match_type=all&limit=1").status,200);
    assert_eq!(search("/v1/search?q=alpha+test&match_type=bad").status,400);
    assert_eq!(runtime.serve_stage_raw_request(policy,"GET","/v1/search?q=alpha&match_type=exact",&[("Authorization",AUTH),("Host","127.0.0.1:8123")]).status,403);
    assert_eq!(fs::read(&path).unwrap(),before);
}

#[test]
fn raw_primary_account_onboarding_link_uses_admitted_username_and_fixed_provider() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'").unwrap();
    drop(db);
    let full="Authorization: Bearer fixture-primary-full\r\n";
    let configured=format!("Authorization: {AUTH}\r\n");
    let link=|arguments:serde_json::Value,headers:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.accounts.add","arguments":arguments}});
        primary_request(&transport,headers,&body,true)
    };
    let tg=link(json!({"provider":"telegram","userio_username":"fictional-foreign"}),full);
    assert_eq!(tg.status,200);
    let tg=&tg.body["result"]["structuredContent"];
    assert_eq!(tg["ok"],true);
    assert_eq!(tg["status"],"awaiting_user");
    assert_eq!(tg["provider"],"telegram");
    assert_eq!(tg["userio_username"],"fictional-other");
    assert_eq!(tg["login_url"],"https://msg.bezrabotnyi.com/login?next=%2Ftelegram-qr%2F");
    assert_eq!(tg["connect_url"],"https://msg.bezrabotnyi.com/telegram-qr/");
    assert_eq!(tg["next_tool"],"userio.accounts.list");
    assert_eq!(tg["instructions"],"Откройте ссылку и войдите в тот же профиль UserIO, который указан в userio_username. Подключение завершите на странице. Нажмите «Показать QR-код» или «Переподключить Telegram». QR-код обновляется автоматически; ссылка остаётся прежней. Отсканируйте его в Telegram: Настройки → Устройства → Подключить устройство. Код входа и облачный пароль вводите только на странице. Для восстановления выберите тот же Telegram-аккаунт.");
    let vk=link(json!({"provider":"vk"}),&configured);
    assert_eq!(vk.status,200);
    let vk=&vk.body["result"]["structuredContent"];
    assert_eq!(vk["userio_username"],"fictional-owner");
    assert_eq!(vk["provider"],"vk-personal");
    assert_eq!(vk["login_url"],"https://msg.bezrabotnyi.com/login?next=%2Faccounts%2Fconnect%2Fnew%3Fservice%3Dvk-personal");
    assert_eq!(vk["connect_url"],"https://msg.bezrabotnyi.com/accounts/connect/new?service=vk-personal");
    let picker=link(json!({}),full);
    assert_eq!(picker.body["result"]["structuredContent"]["provider"],serde_json::Value::Null);
    assert_eq!(picker.body["result"]["structuredContent"]["connect_url"],"https://msg.bezrabotnyi.com/accounts/connect/new");
    assert_eq!(link(json!({"provider":"phone"}),full).body["result"]["structuredContent"]["provider"],"calls");
    assert_eq!(link(json!({"provider":"mail"}),full).body["result"]["structuredContent"]["provider"],"imap");
    assert_eq!(link(json!({"provider":"chatgpt"}),full).body["result"]["structuredContent"]["connect_url"],"https://msg.bezrabotnyi.com/connect-mcp");
    assert_ne!(link(json!({"provider":"https://fixture.invalid"}),full).body["result"]["structuredContent"]["ok"],true);
    assert_ne!(link(json!({}),"Authorization: Bearer fixture-primary-readonly\r\n").body["result"]["structuredContent"]["ok"],true);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES('fictional-other-owner','capability:read','0',0) ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;").unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM provider_accounts",[],|row|row.get::<_,i64>(0)).unwrap(),0);
    drop(db);
    assert_eq!(link(json!({}),full).body["result"]["structuredContent"]["error"],"read_capability_disabled");
}

#[test]
fn raw_primary_exact_id_search_reads_unindexed_live_rows_and_real_coverage() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','capability:read','1',0),('fictional-other-owner','capability:download','0',0)
        ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
        CREATE TABLE user_search_settings(user_id TEXT PRIMARY KEY,enabled INTEGER NOT NULL DEFAULT 0,qdrant_url TEXT NOT NULL DEFAULT '',qdrant_collection TEXT NOT NULL DEFAULT '',embedding_url TEXT NOT NULL DEFAULT '',embedding_model TEXT NOT NULL DEFAULT '',dimensions INTEGER NOT NULL DEFAULT 2048);
        INSERT INTO user_search_settings(user_id,enabled) VALUES('fictional-other-owner',0);
        CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
          ('fictional-other-owner','lookup-chat','k','route','sms','fixture sender',1,'sms:fixture','42','direct'),
          ('fictional-other-owner','other-chat','o','route','whatsapp','other sender',1,'whatsapp:fixture','43','direct'),
          ('fictional-configured-owner','foreign-chat','f','route','sms','foreign sender',1,'sms:foreign','44','direct');
        INSERT INTO contact_names(user_id,source,sender,name,is_explicit,updated_at) VALUES
          ('fictional-other-owner','sms','fixture sender','Fixture display',1,1);
        INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,sender,received_at) VALUES
          (10,'fictional-other-owner','sms','unindexed-message','lookup-chat','unindexed text','fixture sender',2),
          (11,'fictional-other-owner','sms','ambiguous','lookup-chat','sms text','fixture sender',1),
          (12,'fictional-other-owner','whatsapp','ambiguous','other-chat','other text','other sender',3),
          (13,'fictional-configured-owner','sms','foreign-id','foreign-chat','foreign text','foreign sender',4);
        INSERT INTO phone_conversation_aliases VALUES('fictional-other-owner','lookup-alias','lookup-chat');").unwrap();
    drop(db);
    let full="Authorization: Bearer fixture-primary-full\r\n";
    let search=|arguments:serde_json::Value|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.channels.search","arguments":arguments}});
        primary_request(&transport,full,&body,true)
    };
    let conv=search(json!({"conversation_id":"lookup-alias","scope":"message","offset":7,"limit":1}));
    assert_eq!(conv.status,200);
    let conv=&conv.body["result"]["structuredContent"];
    assert_eq!(conv["ok"],true);
    assert_eq!(conv["scope"],"conversation");
    assert_eq!(conv["mode_used"],"exact_id");
    assert_eq!(conv["next_offset"],8);
    assert_eq!(conv["semantic"],json!({"available":false,"enabled":false,"model":"","collection":"","dimensions":0}));
    assert_eq!(conv["coverage"]["text"]["messages"],3);
    assert_eq!(conv["coverage"]["text"]["conversations"],2);
    assert_eq!(conv["results"][0]["id"],"lookup-chat");
    assert_eq!(conv["results"][0]["display_name"],"Fixture display");
    assert_eq!(conv["results"][0]["match_message_id"],"unindexed-message");
    assert_eq!(conv["results"][0]["match_body"],"unindexed text");
    assert_eq!(conv["results"][0]["match_field"],"id");
    assert_eq!(conv["results"][0]["unread_count"],2);
    let msg=search(json!({"message_id":"unindexed-message"}));
    assert_eq!(msg.status,200);
    let msg=&msg.body["result"]["structuredContent"];
    assert_eq!(msg["scope"],"message");
    assert_eq!(msg["mode_used"],"exact_id");
    assert_eq!(msg["results"][0]["message_id"],"unindexed-message");
    assert_eq!(msg["results"][0]["snippet"],"unindexed text");
    assert_eq!(msg["results"][0]["match_type"],"exact");
    assert_eq!(search(json!({"message_id":"ambiguous"})).body["result"]["structuredContent"]["error"],"message_id is ambiguous; provide channel");
    assert_eq!(search(json!({"message_id":"ambiguous","channel":"sms"})).body["result"]["structuredContent"]["results"][0]["snippet"],"sms text");
    for args in [
        json!({"message_id":"foreign-id"}),
        json!({"conversation_id":"foreign-chat"}),
        json!({"conversation_id":"lookup-chat","account_ref":"sms:foreign"}),
        json!({"message_id":"unindexed-message","channel":"whatsapp"}),
        json!({"conversation_id":"lookup-alias","ignored_chats":["lookup-chat"]}),
        json!({"message_id":"unindexed-message","conversation_ids":["other-chat"]}),
    ] {
        let reply=search(args);
        assert_eq!(reply.status,200);
        assert_eq!(reply.body["result"]["structuredContent"]["results"],json!([]));
    }
}
