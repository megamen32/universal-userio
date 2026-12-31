use super::*;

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
fn raw_direct_source_cursor_uses_credential_owner_without_resource_read_grant() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','fixture-mail','other-mail','route','gmail:fixture','Direct owner',2,'gmail:fixture','p1'),
        ('fictional-configured-owner','fixture-mail','configured-mail','route','gmail:fixture','Configured owner',3,'gmail:fixture','p2');
        INSERT INTO user_preferences VALUES
        ('fictional-other-owner','source_cursor:mail','direct-cursor',0),
        ('fictional-other-owner','source_cursor:gmail','',0),
        ('fictional-other-owner','source_cursor:literal%3A','encoded-once',0),
        ('fictional-other-owner','capability:read','0',0),
        ('fictional-configured-owner','source_cursor:mail','configured-cursor',0);
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,direction,deleted_at,provider_read) VALUES
        ('fictional-other-owner','telegram','direct-unread','fixture-mail','sender','Fixture direct content',1,'incoming',NULL,0),
        ('fictional-other-owner','gmail:fixture','direct-deleted','fixture-mail','sender','Fixture deleted',2,'incoming',3,1),
        ('fictional-other-owner','gmail:fixture','direct-outgoing','fixture-mail','sender','Fixture outgoing',3,'outgoing',NULL,0),
        ('fictional-configured-owner','gmail:fixture','configured-id','fixture-mail','sender','Fixture configured',100,'incoming',NULL,0);").unwrap();
    let cookie = "A".repeat(43);
    db.execute("INSERT INTO oauth_sessions(session_hash,user_id,expires_at) VALUES(?1,'fictional-other-owner',4102444800)",
        [crate::private_token_digest::credential_digest(&cookie).as_slice()]).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let personal = "Authorization: Bearer fixture-primary-full\r\n";
    let web = format!("Cookie: userio_web_session={cookie}\r\n");
    let configured = format!("Authorization: {AUTH}\r\n");
    let get = |target: &str, headers: &str| {
        transport.serve_received(request(&transport, "GET", target, headers).unwrap()).unwrap()
    };
    let ids = json!(["direct-outgoing","direct-deleted","direct-unread"]);
    for headers in [personal, web.as_str()] {
        for (target, expected) in [
            ("/v1/source-cursors/%20mail%20?user_id=fictional-configured-owner",
             json!({"source":"mail","cursor":"direct-cursor","recent_message_ids":ids})),
            ("/v1/source-cursors/gmail", json!({"source":"gmail","cursor":"","recent_message_ids":ids})),
            ("/v1/source-cursors/email", json!({"source":"email","cursor":null,"recent_message_ids":ids})),
            ("/v1/source-cursors/literal%253A", json!({"source":"literal%3A","cursor":"encoded-once","recent_message_ids":[]})),
        ] {
            let got = get(target, headers);
            assert_eq!((got.status, got.body), (200, expected));
        }
        let empty = get("/v1/source-cursors/%20", headers);
        assert_eq!((empty.status, empty.body), (400, json!({"error":"source is required"})));
    }
    let got = get("/v1/source-cursors/mail", &configured);
    assert_eq!((got.status,got.body),(200,json!({"source":"mail","cursor":"configured-cursor","recent_message_ids":["configured-id"]})));
    let denied = get("/v1/source-cursors/mail", "Authorization: Bearer fixture-primary-readonly\r\n");
    assert_eq!((denied.status,denied.body),(403,json!({"error":"read_only_token"})));
    assert_eq!(get("/v1/source-cursors/mail", "Authorization: Bearer fictional-other\r\n").status,503);
    assert_eq!(transport.serve_received(request(&transport,"POST","/v1/source-cursors/mail",personal).unwrap()).unwrap().status,403);
    assert_eq!(fs::read(&path).unwrap(),before);
}
