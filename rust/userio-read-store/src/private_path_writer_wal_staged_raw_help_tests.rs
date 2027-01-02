#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_serves_exact_public_help_without_credentials() {
    if !isolated_child("raw_selected_stage_serves_exact_public_help_without_credentials") {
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
    let primary=stage_fixture_wal(db,&path,&backup.0,123,select(Some("9_991"),None,None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup_with_messenger_registry(
        "fictional-help-service",Some("[]")).unwrap();
    let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let docs=include_bytes!("../../../src/universal_userio/static/docs.html");
    let guide=include_bytes!("../../../src/universal_userio/static/connect-mcp.html");
    let phone=include_bytes!("../../../src/universal_userio/static/connect-phone.html");
    for (target,expected) in [
        ("/docs",docs.as_slice()),("/docs/",docs.as_slice()),
        ("/docs/index.html",docs.as_slice()),("/docs?view=short",docs.as_slice()),
        ("/connect-mcp",guide.as_slice()),("/connect-mcp?source=fictional",guide.as_slice()),
        ("/connect-phone",phone.as_slice()),("/connect-phone?fixture=1",phone.as_slice()),
    ] {
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"GET {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        let request=transport.receive_dispatch_request(&mut stream).expect("accepted exact raw HTTP head");
        assert!(NativeConfiguredMetadataTransport::is_frontend_target(request.method(),request.raw_target()));
        assert!(NativeConfiguredMetadataTransport::is_public_help_target(request.raw_target()));
        match transport.serve_frontend_received(request) {
            NativeWebSessionReply::Html(body) => assert_eq!(body.as_slice(),expected,"{target}"),
            _ => panic!("missing public HTML for {target}"),
        }
    }
    for target in ["/docs/other","/docs.html","/docs//","/connect-mcp/","/docs/%2e%2e/connect-mcp","/connect-phone/","/connect-phone.html","/sms-gateway/agent/download"] {
        assert!(!NativeConfiguredMetadataTransport::is_frontend_target("GET",target));
        assert!(!NativeConfiguredMetadataTransport::is_public_help_target(target));
    }
    for method in ["POST","DELETE","PUT","HEAD"] {
        assert!(!NativeConfiguredMetadataTransport::is_frontend_target(method,"/docs"));
        assert!(!NativeConfiguredMetadataTransport::is_frontend_target(method,"/connect-phone"));
    }
}
