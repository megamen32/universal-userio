use super::*;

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
        "../../tests/fixtures/private_read_http_list.json"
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
