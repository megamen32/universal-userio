use super::*;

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
        serde_json::from_str(include_str!("../../tests/fixtures/owner_context_wire.json")).unwrap();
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
