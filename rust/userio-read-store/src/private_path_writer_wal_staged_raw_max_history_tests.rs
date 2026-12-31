#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_literal_max_stored_history_matches_legacy_pages() {
    if !isolated_child("raw_selected_stage_literal_max_stored_history_matches_legacy_pages"){return;}
    use crate::read_process_startup::raw_configured_transport::NativeConfiguredMetadataTransport;
    use serde_json::{json,Value};
    use std::{io::Write,net::{TcpListener,TcpStream}};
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
        INSERT INTO users VALUES('fictional-other','other',X'03',X'04',1,'user',1,1,'password');
        INSERT INTO users VALUES('fictional-noread','noread',X'05',X'06',1,'user',1,1,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary=stage_fixture_wal(db,&path,&backup.0,123,select(Some("9_991"),None,None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    primary.with_primary(|_,writer|{
        writer.execute_batch(include_str!("../tests/fixtures/max_stored_history.sql")).unwrap();
        for (id,bearer,owner) in [
            ("fixture-max","fictional-max-full","fictional-owner"),
            ("fixture-max-noread","fictional-max-noread","fictional-noread"),
        ] {
            writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES(?1,?2,?3,1,'personal','access','full_access')",rusqlite::params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice()]).unwrap();
        }
    }).unwrap();
    let observer=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let version = observer.query_row("PRAGMA data_version",[],|r|r.get::<_,i64>(0)).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup_with_messenger_registry("fictional-max-service",Some("[]")).unwrap();
    let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let history=|arguments:Value,auth:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.messenger.history","arguments":arguments}}).to_string();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream) {Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
    };
    let expected:Value=serde_json::from_str(include_str!("../tests/fixtures/max_stored_history_v1.json")).unwrap();
    let expect=|args:Value,key:&str|{
        let response=history(args,"fictional-max-full");
        assert_eq!(response.status,200);
        let mut value=expected[key].clone();value["ok"]=json!(true);
        assert_eq!(response.body["result"]["structuredContent"],value,"{key}");
    };
    let args=json!({"account_ref":"max:owner","conversation_id":"max-chat","limit":2});
    expect(args.clone(),"first");
    let mut follow=args.clone();follow["cursor"]=expected["first"]["next_cursor"].clone();
    expect(follow.clone(),"second");
    follow["account_ref"]=json!("max:other");
    follow["conversation_id"]=json!("max-other");
    assert_ne!(history(follow,"fictional-max-full").body["result"]["structuredContent"]["ok"],true);
    for (account,chat) in [
        ("max:foreign","max-foreign"),("max:owner","max-foreign"),
        ("max:owner","max-other"),("max:owner","max-bad-source"),
        ("max:owner","max-bad-prefix"),("max:owner","max-bad-id"),("max:owner","max-bad-peer"),("max:owner","max-bad-legacy-id"),
        ("max:disabled","max-disabled"),("max:noread","max-noread"),
    ] {assert_ne!(history(json!({"account_ref":account,"conversation_id":chat}),"fictional-max-full").body["result"]["structuredContent"]["ok"],true);}
    assert_ne!(history(json!({"account_ref":"max:locked","conversation_id":"max-locked"}),"fictional-max-noread").body["result"]["structuredContent"]["ok"],true);
    assert_ne!(history(args.clone(),"fictional-max-service").body["result"]["structuredContent"]["ok"],true);
    let mut refresh=args;refresh["refresh"]=json!(true);
    assert_ne!(history(refresh,"fictional-max-full").body["result"]["structuredContent"]["ok"],true);
    drop(transport);
    // Existing owned-draft housekeeping is unchanged; with no expired
    // drafts in this fixture the route must commit no database changes.
    assert_eq!(observer.query_row("PRAGMA data_version",[],|r|r.get::<_,i64>(0)).unwrap(),version);
    assert_eq!(observer.query_row("SELECT count(*) FROM messages",[],|r|r.get::<_,i64>(0)).unwrap(),8);
    assert_eq!(observer.query_row("SELECT count(*) FROM drafts",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}
