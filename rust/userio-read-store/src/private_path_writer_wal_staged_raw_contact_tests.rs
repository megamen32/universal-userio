#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_exact_search_uses_retained_coverage_cache() {
    if !isolated_child("raw_selected_stage_exact_search_uses_retained_coverage_cache") { return; }
    use crate::read_process_startup::raw_configured_transport::NativeConfiguredMetadataTransport;
    use serde_json::{json, Value};
    use std::{io::Write, net::{TcpListener, TcpStream}};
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
        INSERT INTO users VALUES('fictional-owner','fixture',X'01',X'02',1,'owner',1,1,'password');
        INSERT INTO users VALUES('fictional-other','other',X'03',X'04',1,'user',1,1,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary = stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None))
        .unwrap().activate_selected().unwrap().attach_read_store().unwrap();
    primary.with_primary(|_,writer| writer.execute_batch("
        INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
          ('fictional-owner','capability:read','1',0),('fictional-owner','capability:download','1',0)
          ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','owned-chat','owned-key','route','telegram','sender',NULL,'approve',1,'direct','42','telegram:fixture'),
          ('fictional-other','foreign-chat','foreign-key','route','telegram','other',NULL,'approve',1,'direct','43','telegram:other');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at) VALUES
          ('fictional-owner','telegram','owned-hit','owned-chat','sender','alpha beta','incoming',1),
          ('fictional-other','telegram','foreign-hit','foreign-chat','other','alpha beta','incoming',2);
        INSERT INTO provider_accounts VALUES('fictional-owner','telegram:fixture','telegram','fixture account',1,0,'connector:fixture',1);
        INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename) VALUES
          ('fictional-owner','telegram','owned-hit',0,'document','text/plain','file.txt'),
          ('fictional-owner','telegram','owned-hit',1,'document','text/plain','old.txt'),
          ('fictional-owner','telegram','owned-hit',2,'document','text/plain','unverified.txt');
        INSERT INTO attachment_search_revision(user_id,source,message_id,idx,revision) VALUES
          ('fictional-owner','telegram','owned-hit',0,0),('fictional-owner','telegram','owned-hit',1,0);
        INSERT INTO attachment_search_text(user_id,source,message_id,idx,text) VALUES
          ('fictional-owner','telegram','owned-hit',0,'omega attachment'),
          ('fictional-owner','telegram','owned-hit',1,'stale document'),
          ('fictional-owner','telegram','owned-hit',2,'missing receipt');
        UPDATE message_attachments SET filename='replaced.txt' WHERE user_id='fictional-owner' AND source='telegram' AND message_id='owned-hit' AND idx=1;
    ").unwrap()).unwrap();
    let policy = crate::auth_startup_config::fictional_auth_startup("fictional-stage-search","").unwrap();
    let transport = NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let search = |query: &str, mode: &str, auth: &str| {
        let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"userio.channels.search",
          "arguments":{"query":query,"scope":"message","mode":mode,"match_type":"exact","limit":10}}}).to_string();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream) {
            Ok(request)=>transport.serve_dispatch_received(request).unwrap(),
            Err(reply)=>reply,
        }
    };
    let first=search("alpha beta","text","fictional-stage-search");
    assert_eq!(first.status,200);
    let payload=&first.body["result"]["structuredContent"];
    assert_eq!(payload["results"].as_array().unwrap().len(),1);
    assert_eq!(payload["results"][0]["message_id"],"owned-hit");
    assert_eq!(payload["coverage"]["text"]["messages"],1);
    let second=search("alpha beta","text","fictional-stage-search");
    assert_eq!(second.status,200);
    assert!(second.body["result"]["structuredContent"]["coverage"]["text"]["age_seconds"].as_u64().is_some());
    let extract = search("omega attachment","text","fictional-stage-search");
    assert_eq!(extract.status,200);
    let extract = &extract.body["result"]["structuredContent"];
    assert_eq!(extract["results"].as_array().unwrap().len(),1);
    assert_eq!(extract["results"][0]["message_id"],"owned-hit");
    assert_eq!(extract["results"][0]["snippet"],"alpha beta");
    assert!(!extract["results"][0].to_string().contains("omega attachment"));
    let invalidated = search("stale document","text","fictional-stage-search");
    assert_eq!(invalidated.status,200);
    assert_eq!(invalidated.body["result"]["structuredContent"]["results"],json!([]));
    assert_eq!(search("missing receipt","text","fictional-stage-search").status,503);
    let hybrid=search("alpha beta","hybrid","fictional-stage-search");
    assert_eq!(hybrid.status,200);
    assert_eq!(hybrid.body["result"]["structuredContent"]["semantic"],json!({"available":false,"reason":"not_configured"}));
    assert_eq!(hybrid.body["result"]["structuredContent"]["mode_used"],"text");
    assert_ne!(search("alpha beta","text","wrong-stage-search").body["result"]["structuredContent"]["ok"],Value::Bool(true));
}

#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_stored_channel_chat_history_and_expiry() {
    if !isolated_child("raw_selected_stage_stored_channel_chat_history_and_expiry") { return; }
    use crate::read_process_startup::raw_configured_transport::NativeConfiguredMetadataTransport;
    use serde_json::{json, Value};
    use std::{io::Write, net::{TcpListener, TcpStream}};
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
    primary.with_primary(|_,writer|{
        writer.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
          ('fictional-owner','capability:read','1',0),('fictional-owner','capability:send','0',0)
          ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
          INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','owned-chat','owned-key','route','sms','sender',NULL,'approve',1,'direct','42','sms:fixture'),
          ('fictional-other','foreign-chat','foreign-key','route','sms','other',NULL,'approve',1,'direct','43','sms:foreign');
          INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at) VALUES
          ('fictional-owner','sms','owned-message','owned-chat','sender','fixture body','incoming',1),
          ('fictional-other','sms','foreign-message','foreign-chat','other','foreign body','incoming',2);
          INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,transcript,transcription_status) VALUES
          ('fictional-owner','sms','owned-message',0,'voice','audio/ogg','fixture.ogg','fixture transcript','completed'),
          ('fictional-owner','sms','owned-message',1,'photo','image/png','fixture.png',NULL,NULL);
          INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt) VALUES
          ('fictional-owner','owned-expiry','owned-chat','fixture expired','proposed',1,NULL),
          ('fictional-other','foreign-expiry','foreign-chat','fixture foreign','proposed',1,NULL);").unwrap();
        writer.execute_batch(include_str!("../tests/fixtures/phone_direct_history.sql")).unwrap();
        for (id,bearer,owner,scope) in [
            ("fixture-chat-full","fictional-chat-full","fictional-owner","full_access"),
            ("fixture-chat-ro","fictional-chat-ro","fictional-owner","read_only"),
            ("fixture-chat-foreign","fictional-chat-foreign","fictional-other","full_access"),
        ] {
            writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES(?1,?2,?3,1,'personal','access',?4)",rusqlite::params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
        }
    }).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup("fictional-stage-service","").unwrap();
    let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let read=|arguments:Value,auth:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.channels.read","arguments":arguments}}).to_string();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream) {Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
    };
    let args=json!({"channel":"sms","chat_id":"owned-chat","include_images":false});
    let good=read(args.clone(),"fictional-chat-full");
    assert_eq!(good.status,200);
    let body=&good.body["result"]["structuredContent"];
    assert_eq!(body["ok"],true);
    assert_eq!(body["chat"]["id"],"owned-chat");
    assert_eq!(body["chat"]["messages"][0]["message_id"],"owned-message");
    assert!(body["chat"]["drafts"].as_array().unwrap().iter().all(|d| d["id"]!="owned-expiry"));
    assert_eq!(body["media_delivery"][0]["reason"],"caller_opted_out");
    assert_eq!(body["media_delivery"][1]["ai_input"],"transcript_only");
    assert_eq!(body["media_delivery"][1]["audio_bytes_included"],false);
    assert_ne!(read(args.clone(),"fictional-chat-ro").body["result"]["structuredContent"]["ok"],true);
    assert_ne!(read(args.clone(),"fictional-stage-service").body["result"]["structuredContent"]["ok"],true);
    assert_ne!(read(json!({"channel":"sms","chat_id":"foreign-chat","include_images":false}),"fictional-chat-full").body["result"]["structuredContent"]["ok"],true);
    for args in [
        json!({"channel":"mail","chat_id":"owned-chat","include_images":false}),
        json!({"channel":"sms","chat_id":"owned-chat","ignored_chats":["owned-chat"],"include_images":false}),
        json!({"channel":"telegram","chat_id":"owned-chat","include_images":false}),
        json!({"channel":"sms","chat_id":"owned-chat","history_limit":5,"include_images":false}),
        json!({"channel":"sms","chat_id":"owned-chat","include_images":true}),
    ] { assert_ne!(read(args,"fictional-chat-full").body["result"]["structuredContent"]["ok"],true); }
    let one=read(json!({"channel":"sms","message_id":"owned-message","include_images":false}),"fictional-chat-full");
    assert_eq!(one.body["result"]["structuredContent"]["message"]["message_id"],"owned-message");
    let phone_get=|target:&str,auth:&str|{
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"GET {target} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\n\r\n").unwrap();
        let(mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream){Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
    };
    let detail=phone_get("/v1/conversations/phone-ordinary","fictional-chat-full");
    assert_eq!(detail.status,200);assert_eq!(detail.body["id"],"phone-ordinary");assert_eq!(detail.body["messages"][0]["message_id"],"phone-ordinary-a");assert_eq!(detail.body["phone_history"]["oldest_id"],"phone-ordinary-a");assert_eq!(detail.body["phone_history"]["has_more"],false);
    let phone_reference: Value = serde_json::from_str(include_str!("../tests/fixtures/phone_direct_history.json")).unwrap();
    // Legacy terminal text with a non-UUID sender cannot resolve archive audio.
    let ordinary_terminal = phone_get("/v1/conversations/phone-chat", "fictional-chat-full");
    assert_eq!(ordinary_terminal.status, 200);
    assert_eq!(ordinary_terminal.body, phone_reference["populated"]);
    // All preceding primary-owner and denied requests leave the other
    // owner's proposed draft untouched; check on the retained reader.
    assert_eq!(transport.fictional_stage_draft_exists("fictional-owner","owned-expiry"),Some(false));
    assert_eq!(transport.fictional_stage_draft_exists("fictional-other","foreign-expiry"),Some(true));
    // Legacy conversation() expires the *admitted caller's* old drafts
    // before the scoped conversation lookup, even for an absent target.
    assert_ne!(phone_get("/v1/conversations/phone-chat", "fictional-chat-foreign").status, 200);
    assert_eq!(transport.fictional_stage_draft_exists("fictional-other","foreign-expiry"),Some(false));
    // A plausible canonical archive event with invalid/unproved custody is
    // not known absent. Preserve the refusal without opening real audio.
    assert_eq!(phone_get("/v1/conversations/phone-unverified-archive", "fictional-chat-full").status, 503);
    assert_eq!(phone_get("/v1/conversations/phone-unverified-archive/phone-history?before=phone-archive-anchor&limit=1", "fictional-chat-full").status, 503);
    let page=phone_get("/v1/conversations/phone-chat/phone-history?before=phone-c&limit=1","fictional-chat-full");
    assert_eq!(page.status,200);assert_eq!(page.body["conversation_id"],"phone-chat");assert_eq!(page.body["messages"][0]["message_id"],"phone-b");assert_eq!(page.body["oldest_id"],"phone-b");assert_eq!(page.body["has_more"],true);
    assert_eq!(phone_get("/v1/conversations/phone-chat/phone-history?before=phone-b&limit=1","fictional-chat-full").body["messages"][0]["message_id"],"phone-a");
    let terminal_page = phone_get("/v1/conversations/phone-chat/phone-history?before=phone-d&limit=1", "fictional-chat-full");
    assert_eq!(terminal_page.status, 200);
    assert_eq!(terminal_page.body, phone_reference["terminal_page"]);
    assert_eq!(phone_get("/v1/conversations/phone-chat/phone-history?before=unknown","fictional-chat-full").status,400);
    assert_ne!(phone_get("/v1/conversations/phone-chat/phone-history?before=phone-c","fictional-chat-foreign").status,200);
    let audio_get=|target:&str,auth:&str|{
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"GET {target} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nRange: bytes=0-3\r\n\r\n").unwrap();
        let(mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream){
            Ok(req)=>match transport.serve_phone_audio_received(req){crate::NativePhoneAudioReply::Json{reply,..}=>reply.status,_=>panic!("unproved recording cannot stream")},
            Err(reply)=>reply.status,
        }
    };
    assert_eq!(audio_get("/v1/conversations/phone-chat/call-audio/phone-c/caller","fictional-chat-full"),503);
    assert_eq!(audio_get("/v1/conversations/phone-chat/call-audio/phone-a/caller","fictional-chat-full"),404);
    assert_ne!(audio_get("/v1/conversations/phone-chat/call-audio/phone-c/caller","fictional-chat-foreign"),200);
    drop(transport);
    let db=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM drafts WHERE id='owned-expiry'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    // Only the explicit admitted foreign credential read above may expire it.
    assert_eq!(db.query_row("SELECT count(*) FROM drafts WHERE id='foreign-expiry'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}

#[cfg(feature = "raw-http-transport")]
#[test]
fn raw_selected_stage_literal_first_contact_prepares_canonical_draft_once() {
    if !isolated_child("raw_selected_stage_literal_first_contact_prepares_canonical_draft_once") {return;}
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
    primary.with_primary(|_,writer|{
        writer.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
          ('fictional-owner','capability:send','1',0) ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
          INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
          ('fictional-owner','whatsapp:fixture','whatsapp','fixture WA',1,1,'fixture-only',1),
          ('fictional-owner','whatsapp:other','whatsapp','other WA',1,1,'fixture-only',1),
          ('fictional-owner','sms:fixture','sms','fixture SMS',1,1,'sms-native:default',1),
          ('fictional-owner','sms:disabled','sms','disabled',1,1,'fixture-only',0),
          ('fictional-owner','telegram:fixture','telegram','fixture live',1,1,'fixture-only',1),
          ('fictional-other','sms:foreign','sms','foreign',1,1,'fixture-only',1);
          INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref) VALUES
          ('fictional-owner','conflict-chat','whatsapp:79990000001','whatsapp-reply','whatsapp','79990000001',NULL,'approve',1,'direct','79990000001','whatsapp:other');").unwrap();
        for (id,bearer,scope) in [("fixture-prepare-full","fictional-prepare-full","full_access"),("fixture-prepare-ro","fictional-prepare-ro","read_only")] {
            writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,created_at,kind,token_type,scope) VALUES(?1,'fictional-owner',?2,1,'personal','access',?3)",rusqlite::params![id,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
        }
    }).unwrap();
    let policy=crate::auth_startup_config::fictional_auth_startup("fictional-prepare-service","").unwrap();
    let transport=NativeConfiguredMetadataTransport::fictional_activated_stage(primary,policy);
    let prepare=|arguments:Value,auth:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.messages.prepare","arguments":arguments}}).to_string();
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        let mut client=TcpStream::connect(addr).unwrap();
        write!(client,"POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {auth}\r\nSec-Fetch-Site: same-origin\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        let (mut stream,_)=listener.accept().unwrap();
        match transport.receive_dispatch_request(&mut stream) {Ok(req)=>transport.serve_dispatch_received(req).unwrap(),Err(reply)=>reply}
    };
    let wa=json!({"account_ref":"whatsapp:fixture","identifier":"+7 (999) 000-00-00","text":"  fixture text  ","request_id":"fixture-wa-request-01"});
    let first=prepare(wa.clone(),"fictional-prepare-full");
    assert_eq!(first.status,200);
    let first=&first.body["result"]["structuredContent"];
    assert_eq!(first["ok"],true);
    assert_eq!(first["conversation_id"],"conv_416c4258fdf1cff6f2c641f7");
    assert_eq!(first["draft_id"],"draft_web_ae96c27a2c96366c355f8b20cc3a494b355e42c82830d0643efaae445a928679");
    assert_eq!(first["peer"]["peer_id"],"79990000000");
    assert_eq!(first["body"],"fixture text");
    assert_eq!(first["status"],"proposed");
    assert_eq!(first["approval_required"],true);
    assert_eq!(prepare(wa.clone(),"fictional-prepare-full").body["result"]["structuredContent"],*first);
    assert_eq!(prepare(wa.clone(),"fictional-prepare-service").body["result"]["structuredContent"]["draft_id"],first["draft_id"]);
    let sms=prepare(json!({"account_ref":"sms:fixture","identifier":"8 (999) 000-00-00","text":"fixture sms text","request_id":"fixture-sms-request-01"}),"fictional-prepare-full");
    assert_eq!(sms.status,200);
    let sms=&sms.body["result"]["structuredContent"];
    assert_eq!(sms["conversation_id"],"conv_18aa474e266ed03bbc1bf313");
    assert_eq!(sms["draft_id"],"draft_web_d563d0da08d57141519b6dc151eac416c15b68cd9262273b74110a0fdbf72617");
    assert_eq!(sms["peer"]["peer_id"],"+79990000000");
    assert_ne!(prepare(wa.clone(),"fictional-prepare-ro").body["result"]["structuredContent"]["ok"],true);
    for args in [
        json!({"account_ref":"whatsapp:fixture","identifier":"79990000002","text":"fixture text","request_id":"fixture-wa-request-01"}),
        json!({"account_ref":"whatsapp:fixture","identifier":"79990000001","text":"fixture text","request_id":"fixture-conflict-01"}),
        json!({"account_ref":"sms:foreign","identifier":"79990000000","text":"fixture text","request_id":"fixture-foreign-01"}),
        json!({"account_ref":"sms:disabled","identifier":"79990000000","text":"fixture text","request_id":"fixture-disabled-01"}),
        json!({"account_ref":"telegram:fixture","identifier":"@fixture","text":"fixture text","request_id":"fixture-telegram-01"}),
        json!({"account_ref":"sms:fixture","identifier":"79990000000","text":"fixture text","request_id":"fixture-media-01","media":[]}),
    ] { assert_ne!(prepare(args,"fictional-prepare-full").body["result"]["structuredContent"]["ok"],true); }
    drop(transport);
    let db=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM conversations",[],|row|row.get::<_,i64>(0)).unwrap(),3);
    assert_eq!(db.query_row("SELECT account_ref FROM conversations WHERE id='conflict-chat'",[],|row|row.get::<_,String>(0)).unwrap(),"whatsapp:other");
    assert_eq!(db.query_row("SELECT count(*) FROM conversations WHERE id='conv_8aab34a4d96727fb25cbc398'",[],|row|row.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(db.query_row("SELECT count(*) FROM drafts WHERE status='proposed' AND outbox_receipt IS NULL",[],|row|row.get::<_,i64>(0)).unwrap(),2);
}
