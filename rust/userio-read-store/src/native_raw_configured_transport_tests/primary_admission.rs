use super::*;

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
