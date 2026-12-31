#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_stored_messenger_history_exact_cursor_and_source() {
    if !isolated_child("raw_selected_stage_stored_messenger_history_exact_cursor_and_source"){return;}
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
        INSERT INTO users VALUES('link_fixture','linked',X'05',X'06',1,'user',1,1,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary=stage_fixture_wal(db,&path,&backup.0,123,select(Some("9_991"),None,None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    primary.with_primary(|_,writer|{
        writer.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
          ('fictional-owner','capability:read','1',0),('fictional-owner','capability:send','0',0)
          ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
          INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
          ('fictional-owner','sms:fixture','sms','fixture SMS',1,0,'fixture-only',1),
          ('fictional-owner','whatsapp:fixture','whatsapp','fixture WA',1,0,'fixture-only',1),
          ('fictional-owner','sms:disabled','sms','disabled',0,1,'fixture-only',1),
          ('fictional-other','sms:foreign','sms','foreign',1,1,'fixture-only',1),
          ('link_fixture','sms:linked','sms','linked',1,1,'fixture-only',1);
          INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','history-chat','owned-key','sms','sms','+79990000000',NULL,'approve',1,'direct','+79990000000','sms:fixture'),
          ('fictional-other','foreign-chat','foreign-key','sms','sms','other',NULL,'approve',1,'direct','43','sms:foreign'),
          ('link_fixture','link-chat','link-key','sms','sms','linked',NULL,'approve',1,'direct','44','sms:linked');
          INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,direction,received_at,deleted_at) VALUES
          (100,'fictional-owner','sms','m1','history-chat','+79990000000','first','incoming',1,NULL),
          (101,'fictional-owner','sms','m2','history-chat','+79990000000','second','incoming',2,NULL),
          (102,'fictional-owner','sms','m3','history-chat','+79990000000','third','outgoing',2,NULL),
          (103,'fictional-owner','sms','deleted','history-chat','+79990000000','deleted','incoming',3,4),
          (104,'fictional-other','sms','foreign','foreign-chat','other','foreign body','incoming',4,NULL);
          INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,size,attachment_id) VALUES
          ('fictional-owner','sms','m2',7,'document','text/plain','fixture.txt',4,'fixture-media');
          INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt) VALUES
          ('fictional-owner','owned-history-expiry','history-chat','fixture expired','proposed',1,NULL),
          ('fictional-other','foreign-history-expiry','foreign-chat','fixture foreign','proposed',1,NULL);").unwrap();
        for (id,bearer,owner) in [("fixture-history","fictional-history-full","fictional-owner"),("fixture-linked-history","fictional-linked-history","link_fixture")] {
            writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES(?1,?2,?3,1,'personal','access','full_access')",rusqlite::params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice()]).unwrap();
        }
    }).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup_with_messenger_registry("fictional-history-service",Some("[]")).unwrap();
    assert!(policy.proves_empty_messenger_registry());
    assert!(!crate::auth_startup_config::fictional_auth_startup_with_messenger_registry("fictional-history-service",Some("[{}]")).unwrap().proves_empty_messenger_registry());
    assert!(!crate::auth_startup_config::fictional_auth_startup_with_messenger_registry("fictional-history-service",Some("")).unwrap().proves_empty_messenger_registry());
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
    let args=json!({"account_ref":"sms:fixture","conversation_id":"history-chat","limit":2});
    let first=history(args.clone(),"fictional-history-full");
    assert_eq!(first.status,200);
    let first=&first.body["result"]["structuredContent"];
    assert_eq!(first["ok"],true);
    assert_eq!(first["schema"],"userio.messenger.v1");
    assert_eq!(first["mode"],"stored");
    assert_eq!(first["fresh"],false);
    assert_eq!(first["partial"],true);
    assert_eq!(first["more_stored"],true);
    assert_eq!(first["messages"][0]["source"]["message_id"],"m2");
    assert_eq!(first["messages"][0]["source"]["provider_message_id"],"m2");
    assert_eq!(first["messages"][0]["source"]["account_ref"],"sms:fixture");
    assert_eq!(first["messages"][0]["author"]["role"],"interlocutor");
    assert_eq!(first["messages"][0]["media"][0],json!({"kind":"document","filename":"fixture.txt","content_type":"text/plain","size":4,"idx":7,"message_id":"m2","attachment_index":0,"attachment_id":"fixture-media"}));
    assert_eq!(first["messages"][1]["source"]["message_id"],"m3");
    assert_eq!(first["messages"][1]["author"]["role"],"owner");
    assert_eq!(first["next_cursor"],"eyJhY2NvdW50X3JlZiI6InNtczpmaXh0dXJlIiwiYXQiOjIuMCwiY29udmVyc2F0aW9uX2lkIjoiaGlzdG9yeS1jaGF0Iiwicm93aWQiOjEwMX0=");
    let mut second=args.clone();second["cursor"]=first["next_cursor"].clone();
    let next=history(second.clone(),"fictional-history-full");
    assert_eq!(next.status,200);
    let next=&next.body["result"]["structuredContent"];
    assert_eq!(next["messages"].as_array().unwrap().len(),1);
    assert_eq!(next["messages"][0]["source"]["message_id"],"m1");
    assert_eq!(next["next_cursor"],"");
    assert_eq!(next["more_stored"],false);
    second["conversation_id"]=json!("foreign-chat");
    assert_ne!(history(second,"fictional-history-full").body["result"]["structuredContent"]["ok"],true);
    for args in [
        json!({"account_ref":"sms:foreign","conversation_id":"foreign-chat"}),
        json!({"account_ref":"sms:disabled","conversation_id":"history-chat"}),
        json!({"account_ref":"whatsapp:fixture","conversation_id":"history-chat"}),
        json!({"account_ref":"sms:fixture","conversation_id":"history-chat","refresh":true}),
        json!({"account_ref":"sms:fixture","conversation_id":"history-chat","cursor":"invalid"}),
    ] {assert_ne!(history(args,"fictional-history-full").body["result"]["structuredContent"]["ok"],true);}
    assert_ne!(history(json!({"account_ref":"sms:linked","conversation_id":"link-chat"}),"fictional-linked-history").body["result"]["structuredContent"]["ok"],true);
    drop(transport);
    let db=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM drafts WHERE id='owned-history-expiry'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(db.query_row("SELECT count(*) FROM drafts WHERE id='foreign-history-expiry'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
}

#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_literal_matrix_stored_history_matches_legacy_pages() {
    if !isolated_child("raw_selected_stage_literal_matrix_stored_history_matches_legacy_pages"){return;}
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
        writer.execute_batch(include_str!("../tests/fixtures/matrix_stored_history.sql")).unwrap();
        for (id,bearer,owner) in [
            ("fixture-matrix","fictional-matrix-full","fictional-owner"),
            ("fixture-matrix-noread","fictional-matrix-noread","fictional-noread"),
        ] {
            writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES(?1,?2,?3,1,'personal','access','full_access')",rusqlite::params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice()]).unwrap();
        }
    }).unwrap();
    let observer=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let version = observer.query_row("PRAGMA data_version",[],|r|r.get::<_,i64>(0)).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup_with_messenger_registry("fictional-matrix-service",Some("[]")).unwrap();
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
    let expected:Value=serde_json::from_str(include_str!("../tests/fixtures/matrix_stored_history_v1.json")).unwrap();
    let expect=|args:Value,key:&str|{
        let response=history(args,"fictional-matrix-full");
        assert_eq!(response.status,200);
        let mut value=expected[key].clone();value["ok"]=json!(true);
        assert_eq!(response.body["result"]["structuredContent"],value,"{key}");
    };
    let args=json!({"account_ref":"matrix:fixture","conversation_id":"matrix-chat","limit":2});
    expect(args.clone(),"first");
    let mut follow=args.clone();follow["cursor"]=expected["first"]["next_cursor"].clone();
    expect(follow.clone(),"second");
    expect(json!({"account_ref":"sms:fixture","conversation_id":"sms-chat"}),"sms");
    expect(json!({"account_ref":"whatsapp:fixture","conversation_id":"wa-chat"}),"wa");
    follow["account_ref"]=json!("matrix:other");
    follow["conversation_id"]=json!("wrong-account-chat");
    assert_ne!(history(follow,"fictional-matrix-full").body["result"]["structuredContent"]["ok"],true);
    for (account,chat) in [
        ("matrix:foreign","foreign-chat"),("matrix:fixture","foreign-chat"),
        ("matrix:fixture","alias-source-chat"),("matrix:fixture","wrong-account-chat"),
        ("matrix:disabled","disabled-chat"),("matrix:no-account-read","noread-chat"),
    ] {assert_ne!(history(json!({"account_ref":account,"conversation_id":chat}),"fictional-matrix-full").body["result"]["structuredContent"]["ok"],true);}
    assert_ne!(history(json!({"account_ref":"matrix:locked","conversation_id":"locked-chat"}),"fictional-matrix-noread").body["result"]["structuredContent"]["ok"],true);
    assert_ne!(history(args.clone(),"fictional-matrix-service").body["result"]["structuredContent"]["ok"],true);
    let mut refresh=args;refresh["refresh"]=json!(true);
    assert_ne!(history(refresh,"fictional-matrix-full").body["result"]["structuredContent"]["ok"],true);
    drop(transport);
    // Existing owned-draft housekeeping is unchanged; with no expired
    // drafts in this fixture the route must commit no database changes.
    assert_eq!(observer.query_row("PRAGMA data_version",[],|r|r.get::<_,i64>(0)).unwrap(),version);
    assert_eq!(observer.query_row("SELECT count(*) FROM messages",[],|r|r.get::<_,i64>(0)).unwrap(),7);
    assert_eq!(observer.query_row("SELECT count(*) FROM drafts",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}

#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_literal_dion_stored_history_matches_legacy_pages() {
    if !isolated_child("raw_selected_stage_literal_dion_stored_history_matches_legacy_pages"){return;}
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
        writer.execute_batch(include_str!("../tests/fixtures/dion_stored_history.sql")).unwrap();
        for (id,bearer,owner) in [
            ("fixture-dion","fictional-dion-full","fictional-owner"),
            ("fixture-dion-noread","fictional-dion-noread","fictional-noread"),
        ] {
            writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES(?1,?2,?3,1,'personal','access','full_access')",rusqlite::params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice()]).unwrap();
        }
    }).unwrap();
    let observer=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let version = observer.query_row("PRAGMA data_version",[],|r|r.get::<_,i64>(0)).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup_with_messenger_registry("fictional-dion-service",Some("[]")).unwrap();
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
    let expected:Value=serde_json::from_str(include_str!("../tests/fixtures/dion_stored_history_v1.json")).unwrap();
    let expect=|args:Value,key:&str|{
        let response=history(args,"fictional-dion-full");
        assert_eq!(response.status,200);
        let mut value=expected[key].clone();value["ok"]=json!(true);
        assert_eq!(response.body["result"]["structuredContent"],value,"{key}");
    };
    let args=json!({"account_ref":"dion:owner","conversation_id":"dion-chat","limit":2});
    expect(args.clone(),"first");
    let mut follow=args.clone();follow["cursor"]=expected["first"]["next_cursor"].clone();
    expect(follow.clone(),"second");
    follow["account_ref"]=json!("dion:other");
    follow["conversation_id"]=json!("dion-other");
    assert_ne!(history(follow,"fictional-dion-full").body["result"]["structuredContent"]["ok"],true);
    for (account,chat) in [
        ("dion:foreign","dion-foreign"),("dion:owner","dion-foreign"),
        ("dion:owner","dion-other"),("dion:owner","dion-bad-source"),
        ("dion:owner","dion-bad-prefix"),("dion:owner","dion-bad-id"),
        ("dion:disabled","dion-disabled"),("dion:noread","dion-noread"),
    ] {assert_ne!(history(json!({"account_ref":account,"conversation_id":chat}),"fictional-dion-full").body["result"]["structuredContent"]["ok"],true);}
    assert_ne!(history(json!({"account_ref":"dion:locked","conversation_id":"dion-locked"}),"fictional-dion-noread").body["result"]["structuredContent"]["ok"],true);
    assert_ne!(history(args.clone(),"fictional-dion-service").body["result"]["structuredContent"]["ok"],true);
    let mut refresh=args;refresh["refresh"]=json!(true);
    assert_ne!(history(refresh,"fictional-dion-full").body["result"]["structuredContent"]["ok"],true);
    drop(transport);
    // Existing owned-draft housekeeping is unchanged; with no expired
    // drafts in this fixture the route must commit no database changes.
    assert_eq!(observer.query_row("PRAGMA data_version",[],|r|r.get::<_,i64>(0)).unwrap(),version);
    assert_eq!(observer.query_row("SELECT count(*) FROM messages",[],|r|r.get::<_,i64>(0)).unwrap(),6);
    assert_eq!(observer.query_row("SELECT count(*) FROM drafts",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}

#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_exact_conversation_search_ranks_current_complete_contacts_and_messages() {
    if !isolated_child("raw_selected_stage_exact_conversation_search_ranks_current_complete_contacts_and_messages"){return;}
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
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary=stage_fixture_wal(db,&path,&backup.0,123,select(Some("9_991"),None,None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    primary.with_primary(|_,writer|{writer.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
          ('fictional-owner','capability:read','1',0),('fictional-owner','capability:download','1',0)
          ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
          INSERT INTO user_search_settings(user_id,enabled,updated_at) VALUES('fictional-owner',0,1);
          INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
          ('fictional-owner','sms:fixture','sms','fixture SMS',1,0,'fixture-only',1);
          INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','contact-chat','contact-key','sms','sms','Alpha Beta Person',NULL,'approve',10,'direct','42','sms:fixture'),
          ('fictional-owner','message-chat','message-key','sms','sms','Other',NULL,'approve',30,'direct','43','sms:fixture'),
          ('fictional-owner','attachment-chat','attachment-key','sms','sms','Another',NULL,'approve',40,'direct','44','sms:fixture'),
          ('fictional-owner','stale-chat','stale-key','sms','sms','Unrelated',NULL,'approve',40,'direct','45','sms:fixture'),
          ('fictional-other','foreign-chat','foreign-key','sms','sms','Alpha Beta Foreign',NULL,'approve',50,'direct','46','sms:foreign');
          INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at) VALUES
          ('fictional-owner','sms','contact-latest','contact-chat','Alpha Beta Person','latest context','incoming',20),
          ('fictional-owner','sms','message-old','message-chat','Other','alpha beta old','incoming',1),
          ('fictional-owner','sms','message-new','message-chat','Other','alpha beta newer','incoming',5),
          ('fictional-owner','sms','attachment-message','attachment-chat','Another','body not match','incoming',9);
          INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename) VALUES
          ('fictional-owner','sms','attachment-message',0,'document','text/plain','fixture.txt');
          INSERT INTO attachment_search_revision(user_id,source,message_id,idx,revision) VALUES('fictional-owner','sms','attachment-message',0,0);
          INSERT INTO attachment_search_text(user_id,source,message_id,idx,text) VALUES('fictional-owner','sms','attachment-message',0,'alpha beta');
          UPDATE search_documents SET text='stale token' WHERE user_id='fictional-owner' AND conversation_id='stale-chat' AND kind='contact';
    ").unwrap();
        writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES('fixture-list-full','fictional-owner',?1,1,'personal','access','full_access')",
            [crate::private_token_digest::credential_digest("fictional-list-full").as_slice()]).unwrap();
    }).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup("fictional-conversation-search","").unwrap();
    let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let call=|tool:&str,arguments:Value,auth:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":tool,"arguments":arguments}}).to_string();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream) {Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
    };
    let search=|args|call("userio.channels.search",args,"fictional-conversation-search");
    let list=|args|call("userio.channels.list",args,"fictional-list-full");
    let args=json!({"query":"alpha beta","scope":"conversation","mode":"text","match_type":"exact","limit":10});
    let first=search(args.clone());
    assert_eq!(first.status,200);
    let first=&first.body["result"]["structuredContent"];
    assert_eq!(first["scope"],"conversation");
    assert_eq!(first["mode_used"],"text");
    assert_eq!(first["semantic"],json!({"available":false,"enabled":false,"model":"","collection":"","dimensions":0}));
    assert_eq!(first["coverage"]["text"]["messages"],4);
    assert_eq!(first["coverage"]["text"]["conversations"],4);
    let hits=first["results"].as_array().unwrap();
    assert_eq!(hits.iter().map(|r|r["id"].as_str().unwrap()).collect::<Vec<_>>(),["contact-chat","attachment-chat","message-chat"]);
    assert_eq!(hits[0]["match_field"],"contact");
    assert_eq!(hits[0]["match_message_id"],"contact-latest");
    assert_eq!(hits[0]["preview"],"latest context");
    assert_eq!(hits[1]["match_field"],"message");
    assert_eq!(hits[1]["match_body"],"body not match");
    assert_eq!(hits[2]["match_message_id"],"message-new");
    assert_eq!(hits[2]["unread_count"],2);
    let mut page=args.clone();page["limit"]=json!(1);page["offset"]=json!(1);
    let second=search(page);
    assert_eq!(second.body["result"]["structuredContent"]["results"][0]["id"],"attachment-chat");
    let mut allowed=args.clone();allowed["limit"]=json!(1);allowed["conversation_ids"]=json!(["message-chat"]);
    assert_eq!(search(allowed).body["result"]["structuredContent"]["results"],json!([]));
    let mut all=args.clone();all["match_type"]=json!("all");all["limit"]=json!(1);
    assert_eq!(search(all.clone()).body["result"]["structuredContent"]["results"][0]["id"],"contact-chat");
    all["limit"]=json!(10);assert_eq!(search(all).status,503);
    let list_args=json!({"search":"alpha beta","scope":"conversation","mode":"text","match_type":"exact","limit":10});
    let listed=list(list_args.clone());
    assert_eq!(listed.status,200);
    let listed=&listed.body["result"]["structuredContent"];
    assert_eq!(listed["results"],first["results"]);
    assert_eq!(listed["chats"].as_array().unwrap().len(),3);
    assert_eq!(listed["chats"][0]["id"],"contact-chat");
    assert_eq!(listed["chats"][0]["channel"],"sms");
    assert_eq!(listed["chats"][0]["title"],"Alpha Beta Person");
    assert_eq!(listed["chats"][0]["last_message_snippet"],"latest context");
    assert_eq!(listed["chats"][0]["unread"],1);
    let message_list=list(json!({"search":"alpha beta","scope":"message","mode":"text","match_type":"exact","limit":10}));
    assert_eq!(message_list.status,200);
    assert_eq!(message_list.body["result"]["structuredContent"]["scope"],"message");
    assert!(message_list.body["result"]["structuredContent"].get("chats").is_none());
    let plain=list(json!({"limit":10}));assert_eq!(plain.status,200); // Unqualified stored adapter.
    let plain=&plain.body["result"]["structuredContent"];assert_eq!(plain["ok"],true);assert!(plain.get("results").is_none());
    let mut ids=plain["chats"].as_array().unwrap().iter().map(|chat|chat["id"].as_str().unwrap()).collect::<Vec<_>>();ids.sort_unstable();
    assert_eq!(ids,["attachment-chat","contact-chat","message-chat","stale-chat"]);
    assert_eq!(list(json!({"channel":"sms","limit":10})).status,403); // Explicit SMS requires provider sync.
    assert_ne!(call("userio.channels.list",list_args,"fictional-conversation-search").body["result"]["structuredContent"]["ok"],true);
    let mut stale=args;stale["query"]=json!("stale token");
    assert_eq!(search(stale).status,503);
}

#[test]
fn raw_selected_stage_company_fetch_rechecks_current_eligibility() {
    if !isolated_child("raw_selected_stage_company_fetch_rechecks_current_eligibility"){return;}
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
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary=stage_fixture_wal(db,&path,&backup.0,123,select(Some("9_991"),None,None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    primary.with_primary(|_,writer|{writer.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
          ('fictional-owner','capability:read','1',0),('fictional-owner','capability:download','0',0)
          ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
          INSERT INTO user_search_settings(user_id,enabled,updated_at) VALUES('fictional-owner',0,1);
          INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
          ('fictional-owner','sms:fixture','sms','fixture SMS',1,0,'fixture-only',1);
          INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','allowed-chat','allowed-key','sms','sms','Fixture Sender',NULL,'approve',10,'direct','42','sms:fixture'),
          ('fictional-owner','ignored-chat','ignored-key','sms','sms','Ignored Sender',NULL,'approve',30,'direct','43','sms:fixture'),
          ('fictional-other','foreign-chat','foreign-key','sms','sms','Foreign Sender',NULL,'approve',30,'direct','44','sms:foreign');
          INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at) VALUES
          ('fictional-owner','sms','allowed-msg','allowed-chat','Fixture Sender','actual private fixture text','incoming',20),
          ('fictional-owner','sms','ineligible','allowed-chat','Fixture Sender','ineligible text','incoming',21),
          ('fictional-owner','sms','outgoing','allowed-chat','Fixture Sender','outgoing text','outgoing',22),
          ('fictional-owner','sms','ignored','ignored-chat','Ignored Sender','ignored text','incoming',23),
          ('fictional-other','sms','foreign','foreign-chat','Foreign Sender','foreign text','incoming',24);
          INSERT INTO workspace_chat_rules(user_id,conversation_id,action,reason,created_at,updated_at) VALUES
          ('fictional-owner','allowed-chat','allow','fixture allow',1,1),
          ('fictional-owner','ignored-chat','ignore','fixture ignore',1,1);
          INSERT INTO workspace_events(user_id,source,message_id,conversation_id,eligible) VALUES
          ('fictional-owner','sms','allowed-msg','allowed-chat',1),
          ('fictional-owner','sms','ineligible','allowed-chat',0),
          ('fictional-owner','sms','outgoing','allowed-chat',1),
          ('fictional-owner','sms','ignored','ignored-chat',1),
          ('fictional-other','sms','foreign','foreign-chat',1);
    ").unwrap();
        writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES('fixture-company-full','fictional-owner',?1,1,'personal','access','full_access')",
            [crate::private_token_digest::credential_digest("fictional-company-full").as_slice()]).unwrap();
        writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES('fixture-company-restricted','fictional-owner',?1,1,'personal','access','read_only')",
            [crate::private_token_digest::credential_digest("fictional-company-restricted").as_slice()]).unwrap();
    }).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup("fictional-company-fetch","").unwrap();
    let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let call=|tool:&str,arguments:Value,auth:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":tool,"arguments":arguments}}).to_string();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream) {Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
    };

    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let identity=|source:&str,account:&str,chat:&str,message:&str| URL_SAFE_NO_PAD.encode(json!([source,account,chat,message]).to_string());
    let fetch=|id:String|call("fetch",json!({"id":id}),"fictional-company-full");
    let id=identity("sms","sms:fixture","allowed-chat","allowed-msg");
    let normal=fetch(id.clone());
    assert_eq!(normal.status,200);
    let result=&normal.body["result"]["structuredContent"];
    assert_eq!(result["id"],id);
    assert_eq!(result["title"],"Fixture Sender");
    assert_eq!(result["text"],"actual private fixture text");
    assert_eq!(result["metadata"],json!({"source":"sms","received_at":20.0}));
    assert!(result.get("url").is_some());
    for id in [
        identity("sms","sms:fixture","allowed-chat","ineligible"),
        identity("sms","sms:fixture","allowed-chat","outgoing"),
        identity("sms","sms:fixture","ignored-chat","ignored"),
        identity("sms","sms:foreign","foreign-chat","foreign"),
        identity("sms","sms:foreign","allowed-chat","allowed-msg"),
        identity("whatsapp","sms:fixture","allowed-chat","allowed-msg"),
        identity("sms","sms:fixture","ignored-chat","allowed-msg"),
        "not-an-id".to_owned()
    ] { assert_eq!(fetch(id).body["result"]["structuredContent"],json!({"ok":false,"error":"not found"})); }
    assert_ne!(call("fetch",json!({"id":id}),"fictional-company-restricted").body["result"]["structuredContent"]["text"],"actual private fixture text");
    assert_ne!(call("fetch",json!({"id":id}),"fictional-company-fetch").body["result"]["structuredContent"]["text"],"actual private fixture text");
}


#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_stored_sms_account_events_read_only_scope() {
    if !isolated_child("raw_selected_stage_stored_sms_account_events_read_only_scope"){return;}
    use crate::read_process_startup::raw_configured_transport::NativeConfiguredMetadataTransport;
    use serde_json::{json,Value};
    use std::{io::Write,net::{TcpListener,TcpStream}};
    for registry in [Some("[]"),Some("[{}]"),None] {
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
            INSERT INTO users VALUES('fictional-disabled','disabled',X'05',X'06',1,'user',1,1,'password');
            INSERT INTO users VALUES('link_fixture','linked',X'07',X'08',1,'user',1,1,'password');
            INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
        let mut primary=stage_fixture_wal(db,&path,&backup.0,123,select(Some("9_991"),None,None))
            .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
        primary.with_primary(|_,writer|{
            writer.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
              ('fictional-owner','capability:read','1',0),('fictional-owner','capability:send','0',0),
              ('fictional-disabled','capability:read','0',0)
              ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
              INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
              ('fictional-owner','sms:fixture','sms','fixture SMS',1,0,'fixture-only',1),
              ('fictional-owner','sms:second','sms','fixture second',1,0,'fixture-only',1),
              ('fictional-owner','sms:disabled','sms','fixture disabled',0,0,'fixture-only',1),
              ('fictional-owner','wa:fixture','whatsapp','fixture WA',1,0,'fixture-only',1),
              ('fictional-other','sms:foreign','sms','fixture foreign',1,0,'fixture-only',1),
              ('fictional-disabled','sms:fixture','sms','fixture read disabled',1,0,'fixture-only',1),
              ('link_fixture','sms:linked','sms','fixture linked',1,0,'fixture-only',1);
              INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
              ('fictional-owner','events-chat','owned-key','sms','sms','fictional-sender',NULL,'approve',1,'direct','fictional-peer','sms:fixture'),
              ('fictional-owner','second-chat','second-key','sms','sms','fictional-second',NULL,'approve',1,'direct','fictional-peer2','sms:second'),
              ('fictional-other','foreign-chat','foreign-key','sms','sms','fictional-other',NULL,'approve',1,'direct','fictional-peer3','sms:foreign');
              INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at,deleted_at) VALUES
              ('fictional-owner','sms','m1','events-chat','fictional-sender','first','incoming',1,NULL),
              ('fictional-owner','sms','other','second-chat','fictional-second','other account','incoming',2,NULL),
              ('fictional-owner','sms','reconciled','events-chat','fictional-sender','history','incoming',3,NULL),
              ('fictional-owner','sms','outgoing','events-chat','fictional-sender','outgoing','outgoing',4,NULL),
              ('fictional-owner','sms','deleted','events-chat','fictional-sender','deleted','incoming',5,9),
              ('fictional-other','sms','foreign','foreign-chat','fictional-other','foreign body','incoming',6,NULL),
              ('fictional-owner','sms','m2','events-chat','fictional-sender','second','incoming',7,NULL),
              ('fictional-owner','sms','final-hidden','events-chat','fictional-sender','last history','incoming',8,NULL);
              INSERT INTO workspace_events(seq,user_id,source,message_id,conversation_id,eligible,reconciled) VALUES
              (1,'fictional-owner','sms','m1','events-chat',1,0),
              (2,'fictional-owner','sms','other','second-chat',1,0),
              (3,'fictional-owner','sms','reconciled','events-chat',1,1),
              (4,'fictional-owner','sms','outgoing','events-chat',1,0),
              (5,'fictional-owner','sms','deleted','events-chat',1,0),
              (6,'fictional-other','sms','foreign','foreign-chat',1,0),
              (7,'fictional-owner','sms','m2','events-chat',0,0),
              (8,'fictional-owner','sms','final-hidden','events-chat',0,1);
              INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt) VALUES
              ('fictional-owner','events-unchanged-draft','events-chat','fixture expired','proposed',1,NULL);").unwrap();
            for (id,bearer,owner) in [
                ("fixture-events","fictional-events-full","fictional-owner"),
                ("fixture-disabled-events","fictional-events-disabled","fictional-disabled"),
                ("fixture-linked-events","fictional-events-linked","link_fixture")
            ] {
                writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES(?1,?2,?3,1,'personal','access','full_access')",rusqlite::params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice()]).unwrap();
            }
            writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES('fixture-events-readonly','fictional-owner',?1,1,'personal','access','read_only')",rusqlite::params![crate::private_token_digest::credential_digest("fictional-events-readonly").as_slice()]).unwrap();
        }).unwrap();
        let observer=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let before:i64=observer.query_row("PRAGMA data_version",[],|r|r.get(0)).unwrap();
        let policy=crate::auth_startup_config::fictional_auth_startup_with_messenger_registry("fictional-events-service",registry).unwrap();
        let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
        let events=|arguments:Value,auth:&str|{
            let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.messenger.events","arguments":arguments}}).to_string();
            let listener=TcpListener::bind("127.0.0.1:0").unwrap();
            let addr=listener.local_addr().unwrap();
            let mut client=TcpStream::connect(addr).unwrap();
            write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            let (mut stream,_)=listener.accept().unwrap();
            match transport.receive_dispatch_request(&mut stream) {Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
        };
        let init=events(json!({"account_ref":"sms:fixture"}),"fictional-events-full");
        if registry==Some("[]") {
            assert_eq!(init.status,200);
            let initial=&init.body["result"]["structuredContent"];
            assert_eq!(initial["ok"],true);
            assert_eq!(initial["initialized"],true);
            assert_eq!(initial["events"],json!([]));
            assert_eq!(initial["head"],8);
            assert_eq!(initial["next_cursor"],8);
            assert_eq!(initial["provider_read_acknowledged"],false);
            let first=events(json!({"account_ref":"sms:fixture","after":0,"limit":1}),"fictional-events-full");
            assert_eq!(first.status,200);
            let first=&first.body["result"]["structuredContent"];
            assert_eq!(first["events"][0]["seq"],1);
            assert_eq!(first["events"][0]["message"]["source"]["message_id"],"m1");
            assert_eq!(first["events"][0]["message"]["author"]["role"],"interlocutor");
            assert_eq!(first["has_more"],true);
            assert_eq!(first["next_cursor"],1);
            let second=events(json!({"account_ref":"sms:fixture","after":1,"limit":1}),"fictional-events-full");
            assert_eq!(second.status,200);
            let second=&second.body["result"]["structuredContent"];
            assert_eq!(second["events"][0]["seq"],7);
            assert_eq!(second["events"][0]["analysis_eligible"],false);
            assert_eq!(second["events"][0]["message"]["source"]["message_id"],"m2");
            assert_eq!(second["has_more"],false);
            assert_eq!(second["next_cursor"],8);
            for account in ["sms:foreign","sms:disabled","sms:missing","wa:fixture"] {
                let denied=events(json!({"account_ref":account,"after":0}),"fictional-events-full");
                assert!(denied.status!=200 || denied.body["result"]["structuredContent"]["ok"]==false);
                assert!(denied.body["result"]["structuredContent"]["events"].is_null());
            }
            for auth in ["fictional-events-disabled","fictional-events-readonly","fictional-events-service","wrong"] {
                let denied=events(json!({"account_ref":"sms:fixture","after":0}),auth);
                assert!(denied.status!=200 || denied.body["result"]["structuredContent"]["ok"]==false);
                assert!(denied.body["result"]["structuredContent"]["events"].is_null());
            }
            let linked=events(json!({"account_ref":"sms:linked","after":0}),"fictional-events-linked");
            assert!(linked.status!=200 || linked.body["result"]["structuredContent"]["ok"]==false);
            assert!(linked.body["result"]["structuredContent"]["events"].is_null());
        } else {
            assert!(init.status!=200 || init.body["result"]["structuredContent"]["ok"]==false);
            assert!(init.body["result"]["structuredContent"]["events"].is_null());
        }
        let after:i64=observer.query_row("PRAGMA data_version",[],|r|r.get(0)).unwrap();
        assert_eq!(after,before,"read-only feed must not commit any state write");
        let drafts:i64=observer.query_row("SELECT COUNT(*) FROM drafts WHERE id='events-unchanged-draft' AND status='proposed'",[],|r|r.get(0)).unwrap();
        assert_eq!(drafts,1);
        drop(transport);
    }
}
