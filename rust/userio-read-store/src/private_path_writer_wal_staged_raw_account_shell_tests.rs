#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_account_shell_uses_existing_verified_principal_gate() {
    if !isolated_child("raw_selected_stage_account_shell_uses_existing_verified_principal_gate") {
        return;
    }
    use crate::read_process_startup::raw_configured_transport::{
        NativeConfiguredMetadataTransport, NativeWebSessionReply,
    };
    use std::{io::Write, net::{TcpListener,TcpStream}};
    let source=Fixture::new();
    let backup=Fixture::new();
    let path=source.0.join("candidate.sqlite3");
    let db=source.connection();
    db.execute_batch("CREATE TABLE users (
        id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
        password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
        role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL,
        auth_kind TEXT NOT NULL DEFAULT 'password');
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        INSERT INTO users VALUES('fictional-owner','fixture',X'01',X'02',1,'owner',1,1,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary=stage_fixture_wal(db,&path,&backup.0,123,select(Some("9_991"),None,None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    primary.with_primary(|_,writer|{
        writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope)
            VALUES('fixture-account-shell','fictional-owner',?1,1,'personal','access','full_access')",
            [crate::private_token_digest::credential_digest("fictional-account-shell-full").as_slice()]).unwrap();
    }).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup_with_messenger_registry(
        "fictional-account-shell-service",Some("[]")).unwrap();
    let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let html=include_bytes!("../../../src/universal_userio/static/connect-accounts.html");
    let request=|target:&str,headers:&str| {
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"GET {target} HTTP/1.1\r\nHost: {addr}\r\n{headers}Connection: close\r\n\r\n").unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        let raw=transport.receive_dispatch_request(&mut stream).expect("accepted exact raw HTTP head");
        assert!(NativeConfiguredMetadataTransport::is_frontend_target(raw.method(),raw.raw_target()));
        transport.serve_frontend_received(raw)
    };
    for target in ["/accounts","/accounts/connect/new","/vk/connect/new","/matrix/connect/new",
        "/mail/connect/new","/vk/community/connect/new","/vk/personal/connect/new","/gmail/connect/new",
        "/accounts/connect/new?fixture=1"] {
        match request(target,"") {
            NativeWebSessionReply::Redirect{location,cookie} => {
                assert_eq!(location,"/login","{target}");
                assert!(cookie.is_none());
            }
            _ => panic!("missing unauthenticated redirect for {target}"),
        }
        match request(target,"Authorization: Bearer fictional-account-shell-full\r\n") {
            NativeWebSessionReply::Html(body) => assert_eq!(body.as_slice(),html,"{target}"),
            _ => panic!("missing authenticated static shell for {target}"),
        }
    }
    match request("/accounts","X-UserIO-Authenticated: 1\r\nX-UserIO-Proxy-Token: fictional-invalid\r\n") {
        NativeWebSessionReply::Redirect{location,cookie} => {assert_eq!(location,"/login");assert!(cookie.is_none());}
        NativeWebSessionReply::Json(reply) => assert!(matches!(reply.status,403|503)),
        _ => panic!("unverified proxy marker must not serve the account shell"),
    }
    match request("/accounts","Authorization: Bearer fictional-account-shell-full\r\nForwarded: proto=https\r\n") {
        NativeWebSessionReply::Json(reply) => assert_eq!(reply.status,403),
        _ => panic!("forwarded header must not enable an unsupported proxy path"),
    }
    for target in ["/accounts/","/accounts/connect","/accounts/connect/other","/vk/callback","/connect-accounts.html"] {
        assert!(!NativeConfiguredMetadataTransport::is_frontend_target("GET",target));
    }
}
