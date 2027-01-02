#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_direct_source_cursor_uses_credential_owner_without_resource_read_grant() {
    if !isolated_child("raw_direct_source_cursor_uses_credential_owner_without_resource_read_grant")
    {
        return;
    }
    use crate::read_process_startup::raw_configured_transport::NativeConfiguredMetadataTransport;
    use serde_json::json;
    use std::{
        io::Write,
        net::{TcpListener, TcpStream},
    };

    // The actual ordinary raw reader intentionally accepts configured-service
    // identity only. Direct stored/web REST runs through the selected stage.
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    db.execute_batch("CREATE TABLE users (
        id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
        password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
        role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL,
        auth_kind TEXT NOT NULL DEFAULT 'password');
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        INSERT INTO users VALUES('fictional-configured-owner','fictional-owner',X'01',X'02',1,'owner',1,1,'password');
        -- The configured owner must be uniquely earliest; the second owner
        -- is distinct and later, retaining independently admitted credentials.
        INSERT INTO users VALUES('fictional-other-owner','fictional-other',X'03',X'04',1,'owner',2,2,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-configured-owner');").unwrap();
    let mut primary =
        stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None))
            .unwrap()
            .activate_selected()
            .unwrap()
            .attach_read_store()
            .unwrap();
    let cookie = "A".repeat(43);
    primary.with_primary(|_,writer|{
        writer.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','fixture-mail','other-mail','route','gmail:fixture','Direct owner',2,'gmail:fixture','p1'),
        ('fictional-configured-owner','fixture-mail','configured-mail','route','gmail:fixture','Configured owner',3,'gmail:fixture','p2');
        INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','source_cursor:mail','direct-cursor',0),
        ('fictional-other-owner','source_cursor:gmail','',0),
        ('fictional-other-owner','source_cursor:literal%3A','encoded-once',0),
        ('fictional-other-owner','capability:read','0',0),
        ('fictional-configured-owner','source_cursor:mail','configured-cursor',0)
        ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,direction,deleted_at,provider_read) VALUES
        ('fictional-other-owner','telegram','direct-unread','fixture-mail','sender','Fixture direct content',1,'incoming',NULL,0),
        ('fictional-other-owner','gmail:fixture','direct-deleted','fixture-mail','sender','Fixture deleted',2,'incoming',3,1),
        ('fictional-other-owner','gmail:fixture','direct-outgoing','fixture-mail','sender','Fixture outgoing',3,'outgoing',NULL,0),
        ('fictional-configured-owner','gmail:fixture','configured-id','fixture-mail','sender','Fixture configured',100,'incoming',NULL,0);").unwrap();
        for (id,bearer,scope) in [
            ("fixture-source-cursor","fixture-primary-full","full_access"),
            ("fixture-source-cursor-readonly","fixture-primary-readonly","read_only"),
        ] {
            writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES(?1,'fictional-other-owner',?2,1,'personal','access',?3)",
                rusqlite::params![id,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
        }
        writer.execute("INSERT INTO oauth_sessions(session_hash,user_id,expires_at) VALUES(?1,'fictional-other-owner',4102444800)",
            [crate::private_token_digest::credential_digest(&cookie).as_slice()]).unwrap();
    }).unwrap();
    let policy =
        crate::auth_startup_config::fictional_auth_startup("fictional-native-raw", "").unwrap();
    let transport = NativeConfiguredMetadataTransport::fictional_activated_stage(primary, policy);
    let before = transport.fictional_stage_data_version().unwrap();
    let personal = "Authorization: Bearer fixture-primary-full\r\n";
    let web = format!("Cookie: userio_web_session={cookie}\r\n");
    let configured = "Authorization: Bearer fictional-native-raw\r\n";
    let request = |method: &str, target: &str, headers: &str| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut client = TcpStream::connect(addr).unwrap();
        write!(
            client,
            "{method} {target} HTTP/1.1\r\nHost: {addr}\r\n{headers}Connection: close\r\n\r\n"
        )
        .unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        match transport.receive_request(&mut stream) {
            Ok(raw) => transport.serve_received(raw).unwrap(),
            Err(reply) => reply,
        }
    };
    let get = |target: &str, headers: &str| request("GET", target, headers);
    // Hold a third main-inode descriptor in this synthetic process only.
    // Normal raw dispatch must continue failing closed until it is released.
    let third = fs::File::open(&path).unwrap();
    assert_eq!(transport.fictional_stage_data_version(), None);
    let refused = get("/v1/source-cursors/mail", personal);
    assert_eq!(refused.status, 503);
    assert!(refused.body.get("recent_message_ids").is_none());
    drop(third);
    assert_eq!(transport.fictional_stage_data_version(), Some(before));
    let ids = json!(["direct-outgoing", "direct-deleted", "direct-unread"]);
    for headers in [personal, web.as_str()] {
        for (target, expected) in [
            (
                "/v1/source-cursors/%20mail%20?user_id=fictional-configured-owner",
                json!({"source":"mail","cursor":"direct-cursor","recent_message_ids":ids}),
            ),
            (
                "/v1/source-cursors/gmail",
                json!({"source":"gmail","cursor":"","recent_message_ids":ids}),
            ),
            (
                "/v1/source-cursors/email",
                json!({"source":"email","cursor":null,"recent_message_ids":ids}),
            ),
            (
                "/v1/source-cursors/literal%253A",
                json!({"source":"literal%3A","cursor":"encoded-once","recent_message_ids":[]}),
            ),
        ] {
            let got = get(target, headers);
            assert_eq!((got.status, got.body), (200, expected));
        }
        let empty = get("/v1/source-cursors/%20", headers);
        assert_eq!(
            (empty.status, empty.body),
            (400, json!({"error":"source is required"}))
        );
    }
    let got = get("/v1/source-cursors/mail", configured);
    assert_eq!(
        (got.status, got.body),
        (
            200,
            json!({"source":"mail","cursor":"configured-cursor","recent_message_ids":["configured-id"]})
        )
    );
    let denied = get(
        "/v1/source-cursors/mail",
        "Authorization: Bearer fixture-primary-readonly\r\n",
    );
    assert_eq!(
        (denied.status, denied.body),
        (403, json!({"error":"read_only_token"}))
    );
    assert_eq!(
        get(
            "/v1/source-cursors/mail",
            "Authorization: Bearer fictional-other\r\n"
        )
        .status,
        503
    );
    assert_eq!(
        request("POST", "/v1/source-cursors/mail", personal).status,
        403
    );
    assert_eq!(
        transport.fictional_stage_data_version(),
        Some(before),
        "metadata reads must not write database state"
    );
}
