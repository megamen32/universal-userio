use super::*;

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
