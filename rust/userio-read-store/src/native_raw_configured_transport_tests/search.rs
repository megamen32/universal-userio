use super::*;

#[test]
fn raw_primary_exact_combined_search_has_real_coverage_and_no_partial_attachment_success() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','capability:read','1',0),('fictional-other-owner','capability:download','1',0)
        ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;").unwrap();
    db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read';
      CREATE TABLE user_search_settings(user_id TEXT PRIMARY KEY, qdrant_url TEXT NOT NULL DEFAULT '',qdrant_collection TEXT NOT NULL DEFAULT '',embedding_url TEXT NOT NULL DEFAULT '',embedding_model TEXT NOT NULL DEFAULT '',dimensions INTEGER NOT NULL DEFAULT 2048);
      ALTER TABLE user_search_settings ADD COLUMN enabled TEXT DEFAULT '0';
      ALTER TABLE user_search_settings ADD COLUMN qdrant_token TEXT DEFAULT '';
      ALTER TABLE user_search_settings ADD COLUMN embedding_token TEXT DEFAULT '';
      ALTER TABLE user_search_settings ADD COLUMN priority_conversations TEXT DEFAULT '';
      ALTER TABLE user_search_settings ADD COLUMN limits_json TEXT DEFAULT '{}';
      CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT,conversation_id TEXT,kind TEXT,message_rowid INTEGER UNIQUE,text TEXT);
      CREATE VIRTUAL TABLE search_fts USING fts5(text,tokenize='trigram');
      CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
      CREATE TABLE attachment_search_text(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,idx INTEGER NOT NULL,text TEXT NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));
      CREATE VIRTUAL TABLE attachment_search_fts USING fts5(text,content='attachment_search_text',content_rowid='rowid',tokenize='trigram');
      INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
        ('fictional-configured-owner','search-chat','k','route','telegram','fixture sender',1,'telegram:fixture','42','direct'),('fictional-other-owner','foreign-search','f','route','telegram','foreign sender',1,'telegram:foreign','43','direct');
      INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,sender,received_at) VALUES
        (10,'fictional-configured-owner','telegram','owned-hit','search-chat','alpha beta','fixture sender',1),
        (11,'fictional-configured-owner','telegram','attachment-hit','search-chat','different text','fixture sender',2),
        (12,'fictional-other-owner','telegram','foreign-hit','foreign-search','alpha beta','foreign sender',3);
      INSERT INTO search_documents VALUES(100,'fictional-configured-owner','search-chat','message',10,'alpha beta'),(101,'fictional-configured-owner','search-chat','message',11,'different text'),(102,'fictional-other-owner','foreign-search','message',12,'alpha beta');
      INSERT INTO search_fts(rowid,text) VALUES(100,'alpha beta'),(101,'different text'),(102,'alpha beta');
      INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename) VALUES('fictional-configured-owner','telegram','attachment-hit',0,'document','','fixture');
      INSERT INTO attachment_search_text VALUES('fictional-configured-owner','telegram','attachment-hit',0,'omega attachment');
      INSERT INTO attachment_search_fts(rowid,text) SELECT rowid,text FROM attachment_search_text;").unwrap();
    drop(db);
    let headers = format!("Authorization: {AUTH}\r\n");
    let search = |q: &str| json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.channels.search","arguments":{"scope":"message","mode":"text","match_type":"exact","query":q}}});
    let reply = primary_request(&transport, &headers, &search("alpha beta"), true);
    assert_eq!(reply.status, 200);
    let payload = &reply.body["result"]["structuredContent"];
    assert_eq!(payload["ok"], true);
    assert_eq!(payload["results"].as_array().unwrap().len(), 1);
    assert_eq!(payload["results"][0]["message_id"], "owned-hit");
    assert_eq!(payload["coverage"]["text"]["messages"], 2);
    assert_eq!(payload["coverage"]["text"]["conversations"], 1);
    assert_eq!(payload["next_offset"], 1);
    assert_eq!(payload["mode_used"], "text");
    assert_eq!(payload["scope"],"message");
    assert_eq!(payload["semantic"]["available"], false);
    let rest=|target:&str|transport.serve_received(request(&transport,"GET",target,&headers).unwrap()).unwrap();
    let settings=rest("/v1/search/settings");
    assert_eq!(settings.status,200);assert_eq!(settings.body,json!({"enabled":false,"qdrant_url":"","qdrant_collection":"","embedding_url":"","embedding_model":"","dimensions":0,"priority_conversations":[],"has_qdrant_key":false,"has_embedding_key":false,"limits":{}}));
    let index=rest("/v1/search/index");
    assert_eq!(index.status,200);assert_eq!(index.body["text"],json!({"messages":2,"conversations":1,"exact":true}));assert_eq!(index.body["semantic"],json!({"available":false,"reason":"not_configured","enabled":false,"collection":"","model":""}));assert_eq!(index.body["scope"],json!({"conversation_ids":[]}));assert_eq!(index.body["text_only"],true);
    let exact=rest("/v1/search?q=alpha+beta&scope=message&mode=text&match_type=exact");
    assert_eq!(exact.status,200);assert_eq!(exact.body["scope"],"message");
    assert_eq!(exact.body["results"][0]["message_id"],"owned-hit");
    assert_eq!(exact.body["results"][0]["analysis_policy"]["conversation_id"],"search-chat");
    assert_eq!(exact.body["coverage"]["text"]["messages"],2);
    assert_eq!(exact.body["semantic"],json!({"available":false,"reason":"not_requested"}));
    let hybrid=rest("/v1/search?q=alpha+beta&scope=message&mode=hybrid&match_type=exact");
    assert_eq!(hybrid.status,200);assert_eq!(hybrid.body["mode_used"],"text");
    assert_eq!(hybrid.body["semantic"],json!({"available":false,"reason":"not_configured"}));
    assert_eq!(rest("/v1/search?q=omega+attachment&scope=message&mode=text&match_type=exact").status,503);
    assert_eq!(rest("/v1/search?q=alpha+beta&scope=message&mode=text&match_type=all&limit=1").status,200);
    let all=rest("/v1/search?q=alpha+beta&scope=message&mode=text&match_type=all&limit=10");
    assert_eq!(all.status,200);assert_eq!(all.body["results"][0]["message_id"],"owned-hit");
    let fuzzy=rest("/v1/search?q=alphx+beta&scope=message&mode=text&match_type=fuzzy");
    assert_eq!(fuzzy.status,200);assert_eq!(fuzzy.body["results"][0]["message_id"],"owned-hit");
    assert_eq!(fuzzy.body["results"][0]["match_type"],"fuzzy");
    assert_eq!(fuzzy.body["results"][0]["score"],0.5);
    assert!(fuzzy.body["results"].as_array().unwrap().iter().all(|row|row["message_id"]!="foreign-hit"));
    let empty=rest("/v1/search?scope=message&mode=hybrid&match_type=exact");
    assert_eq!(empty.status,200);assert_eq!(empty.body["mode_used"],"none");assert_eq!(empty.body["results"],json!([]));
    let TransportRuntime::Read(runtime)=&transport.runtime else{panic!("fixture reader")};
    let (runtime,policy)=runtime.retained_pair();
    let own=runtime.serve_stage_raw_request(policy,"GET","/v1/search?q=alpha+beta&scope=message&mode=text&match_type=exact",&[("Authorization","Bearer fixture-primary-full"),("Host","127.0.0.1:8123")]);
    assert_eq!(own.status,200);assert_eq!(own.body["results"][0]["message_id"],"foreign-hit");
    assert_eq!(
        primary_request(&transport, &headers, &search("omega attachment"), true).status,
        503
    );
    let mut hybrid = search("alpha beta");
    hybrid["params"]["arguments"]["mode"] = json!("hybrid");
    let fallback = primary_request(&transport, &headers, &hybrid, true);
    assert_eq!(fallback.status,200);
    let fallback=&fallback.body["result"]["structuredContent"];
    assert_eq!(fallback["results"][0]["message_id"],"owned-hit");
    assert_eq!(fallback["mode_used"],"text");
    assert_eq!(fallback["semantic"],json!({"available":false,"reason":"not_configured"}));
    let mut all = hybrid.clone();
    all["params"]["arguments"]["match_type"] = json!("all");
    all["params"]["arguments"]["limit"] = json!(1);
    let full = primary_request(&transport, &headers, &all, true);
    assert_eq!(full.status,200);
    assert_eq!(full.body["result"]["structuredContent"]["results"][0]["match_type"],"exact");
    let mut ignored=all.clone();
    ignored["params"]["arguments"]["ignored_chats"]=json!(["search-chat"]);
    let ignored=primary_request(&transport,&headers,&ignored,true);
    assert_eq!(ignored.status,200);
    assert_eq!(ignored.body["result"]["structuredContent"]["results"],json!([]));
    assert_eq!(ignored.body["result"]["structuredContent"]["next_offset"],0);
    all["params"]["arguments"]["limit"] = json!(10);
    assert_eq!(primary_request(&transport,&headers,&all,true).status,503);
    let mut fuzzy = search("alpha beta");
    fuzzy["params"]["arguments"]["match_type"] = json!("fuzzy");
    assert_eq!(primary_request(&transport,&headers,&fuzzy,true).status,503);
    // Actual configured semantic coverage is still not implemented by this route.
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO user_search_settings(user_id,qdrant_url,qdrant_collection,embedding_url,embedding_model)
      VALUES('fictional-configured-owner','https://fixture.invalid','fixture','https://fixture.invalid','fixture-model');").unwrap();
    drop(db);
    assert_eq!(primary_request(&transport,&headers,&hybrid,true).status,503);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DELETE FROM user_search_settings WHERE user_id='fictional-configured-owner';").unwrap();
    drop(db);
    // Stored full tokens use their own verified principal, never the configured owner.
    let stored = "Authorization: Bearer fixture-primary-full\r\n";
    let same_owner = "Authorization: Bearer fixture-primary-read-disabled\r\n";
    let restricted = "Authorization: Bearer fixture-primary-readonly\r\n";
    let direct = primary_request(&transport, stored, &search("alpha beta"), true);
    assert_eq!(direct.status, 200);
    let direct = &direct.body["result"]["structuredContent"];
    assert_eq!(direct["results"].as_array().unwrap().len(), 1);
    assert_eq!(direct["results"][0]["message_id"], "foreign-hit");
    assert_eq!(direct["coverage"]["text"]["messages"], 1);
    let same = primary_request(&transport, same_owner, &search("alpha beta"), true);
    assert_eq!(same.status, 200);
    let same = &same.body["result"]["structuredContent"];
    assert_eq!(same["results"][0]["message_id"],"owned-hit");
    assert_eq!(same["coverage"]["text"]["messages"],2);
    assert!(same["coverage"]["text"]["age_seconds"].as_u64().is_some());
    assert_ne!(primary_request(&transport, restricted, &search("alpha beta"), true).body["result"]["structuredContent"]["ok"],true);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='fictional-configured-owner' AND key='capability:download';
       UPDATE api_tokens SET revoked_at=1 WHERE id='direct';").unwrap();
    drop(db);
    let refusal = primary_request(&transport, &headers, &search("alpha beta"), true);
    assert_ne!(refusal.body["result"]["structuredContent"]["ok"], true);
    assert_ne!(primary_request(&transport, same_owner, &search("alpha beta"), true).body["result"]["structuredContent"]["ok"], true);
    assert_ne!(primary_request(&transport, stored, &search("alpha beta"), true).body["result"]["structuredContent"]["ok"], true);
}

#[test]
fn raw_primary_literal_contact_resolution_uses_exact_owned_enabled_account() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','capability:read','1',0),('fictional-other-owner','capability:send','0',0)
        ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
        INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
          ('fictional-other-owner','sms:fixture','sms','fixture sms',1,0,'fixture-only-reference',1),
          ('fictional-other-owner','whatsapp:fixture','whatsapp','fixture wa',1,0,'fixture-only-reference',1),
          ('fictional-other-owner','matrix:fixture','matrix','fixture matrix',1,0,'fixture-only-reference',1),
          ('fictional-other-owner','sms:disabled','sms','disabled',1,1,'fixture-only-reference',0),
          ('fictional-other-owner','telegram:fixture','telegram','fixture live',1,1,'fixture-only-reference',1),
          ('fictional-configured-owner','sms:foreign','sms','foreign',1,1,'fixture-only-reference',1);").unwrap();
    drop(db);
    let full="Authorization: Bearer fixture-primary-full\r\n";
    let resolve=|account:&str,identifier:&str,headers:&str|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.contacts.resolve",
            "arguments":{"account_ref":account,"identifier":identifier}}});
        primary_request(&transport,headers,&body,true)
    };
    let sms=resolve("sms:fixture","8 (999) 000-00-00",full);
    assert_eq!(sms.status,200);
    let sms=&sms.body["result"]["structuredContent"];
    assert_eq!(sms["peer"],json!({"provider":"sms","account_ref":"sms:fixture","channel":"sms","peer_id":"+79990000000",
        "display_name":"+79990000000","route_id":"sms","peer_kind":"direct","identifier":"8 (999) 000-00-00"}));
    assert!(!sms.to_string().contains("fixture-only-reference"));
    let wa=resolve("whatsapp:fixture","+7 (999) 000-00-00",full);
    assert_eq!(wa.body["result"]["structuredContent"]["peer"]["peer_id"],"79990000000");
    assert_eq!(wa.body["result"]["structuredContent"]["peer"]["route_id"],"whatsapp-reply");
    let matrix=resolve("matrix:fixture","!room:fixture.invalid",full);
    assert_eq!(matrix.body["result"]["structuredContent"]["peer"],json!({"provider":"matrix","account_ref":"matrix:fixture",
        "channel":"matrix:fixture","peer_id":"!room:fixture.invalid","display_name":"!room:fixture.invalid",
        "route_id":"matrix-read-only","peer_kind":"group","identifier":"!room:fixture.invalid"}));
    for (account,identifier,code) in [
        ("sms:foreign","+79990000000","contact_account_not_found"),
        ("sms:disabled","+79990000000","contact_account_disabled"),
        ("sms:fixture","123","contact_phone_required"),
        ("matrix:fixture","@not-room:fixture.invalid","contact_matrix_room_id_required"),
    ] {
        let reply=resolve(account,identifier,full);
        assert_eq!(reply.status,200);
        assert_eq!(reply.body["result"]["structuredContent"]["code"],code);
        assert_eq!(reply.body["result"]["structuredContent"]["ok"],false);
    }
    assert_eq!(resolve("telegram:fixture","@fixture",full).status,503);
    assert_ne!(resolve("sms:fixture","+79990000000","Authorization: Bearer fixture-primary-readonly\r\n").body["result"]["structuredContent"]["ok"],true);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='fictional-other-owner' AND key='capability:read'").unwrap();
    drop(db);
    assert_eq!(resolve("sms:fixture","+79990000000",full).body["result"]["structuredContent"]["error"],"read_capability_disabled");
}

#[test]
fn raw_primary_gmail_literal_contact_resolution_preserves_read_scope() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','capability:read','1',0),('fictional-other-owner','capability:send','0',0)
        ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
        INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled) VALUES
          ('fictional-other-owner','gmail:fixture','gmail','Fixture gmail',1,0,'himalaya:gmail',1),
          ('fictional-other-owner','gmail:named','gmail','Fixture named',1,0,'himalaya:fictional-mail',1),
          ('fictional-other-owner','gmail:opaque','gmail','Fixture unsupported',1,0,'fixture-only-reference',1),
          ('fictional-other-owner','gmail:disabled','gmail','Fixture disabled',1,1,'himalaya:gmail',0),
          ('fictional-configured-owner','gmail:foreign','gmail','Fixture foreign',1,1,'himalaya:gmail',1);").unwrap();
    drop(db);
    let full = "Authorization: Bearer fixture-primary-full\r\n";
    let resolve = |account: &str, identifier: &str, headers: &str| {
        let body = json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{
            "name":"userio.contacts.resolve","arguments":{"account_ref":account,"identifier":identifier}}});
        primary_request(&transport, headers, &body, true)
    };
    for (account, identifier, label) in [
        ("gmail:fixture", "MiXeD@Example.invalid", "gmail"),
        ("gmail:named", "Fixture Person <MiXeD@Example.invalid>", "gmail:fictional-mail"),
    ] {
        let reply = resolve(account, identifier, full);
        assert_eq!(reply.status, 200);
        let body = &reply.body["result"]["structuredContent"];
        assert_eq!(body, &json!({"ok":true,"peer":{"provider":"gmail","account_ref":account,
            "channel":label,"peer_id":"mixed@example.invalid","display_name":"mixed@example.invalid",
            "route_id":"gmail-read-only","peer_kind":"direct","identifier":identifier}}));
        assert!(!body.to_string().contains("himalaya:"));
    }
    for (account, identifier, reason) in [
        ("gmail:fixture", "not-mail", "contact_mail_address_required"),
        ("gmail:fixture", "missing-domain@example", "contact_mail_address_required"),
        ("gmail:fixture", "one@example.invalid, two@example.invalid", "contact_mail_address_required"),
        ("gmail:foreign", "mixed@example.invalid", "contact_account_not_found"),
        ("gmail:disabled", "mixed@example.invalid", "contact_account_disabled"),
    ] {
        let reply = resolve(account, identifier, full);
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["result"]["structuredContent"],
            json!({"ok":false,"error":reason,"code":reason}));
    }
    let unknown = resolve("gmail:opaque", "mixed@example.invalid", full);
    assert_eq!(unknown.status, 503);
    assert!(!unknown.body.to_string().contains("fixture-only-reference"));
    let denied = resolve("gmail:fixture", "mixed@example.invalid", "Authorization: Bearer fixture-primary-readonly\r\n");
    assert_ne!(denied.body["result"]["structuredContent"]["ok"], true);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='fictional-other-owner' AND key='capability:read'").unwrap();
    drop(db);
    let denied = resolve("gmail:fixture", "mixed@example.invalid", full);
    assert_eq!(denied.body["result"]["structuredContent"]["error"], "read_capability_disabled");
}

#[test]
fn actual_spa_exact_conversation_search_prioritizes_contact_and_keeps_scope(){
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE IF NOT EXISTS contact_names(user_id TEXT COLLATE NOCASE NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,name TEXT NOT NULL,updated_at REAL NOT NULL,is_explicit INTEGER NOT NULL,PRIMARY KEY(user_id,source,sender));
      CREATE TABLE IF NOT EXISTS search_profiles(user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,username TEXT NOT NULL DEFAULT '',first_name TEXT NOT NULL DEFAULT '',last_name TEXT NOT NULL DEFAULT '',phone TEXT NOT NULL DEFAULT '',PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE search_documents(id INTEGER PRIMARY KEY,user_id TEXT NOT NULL,conversation_id TEXT NOT NULL,kind TEXT NOT NULL,message_rowid INTEGER UNIQUE,text TEXT NOT NULL);
      CREATE VIRTUAL TABLE search_fts USING fts5(text,content='search_documents',content_rowid='id',tokenize='trigram');
      CREATE TABLE attachment_search_text(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,idx INTEGER NOT NULL,text TEXT NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));
      CREATE VIRTUAL TABLE attachment_search_fts USING fts5(text,content='attachment_search_text',content_rowid='rowid',tokenize='trigram');
      INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES('fictional-other-owner','capability:read','1',0),('fictional-other-owner','capability:download','1',0) ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
      INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
        ('fictional-other-owner','contact-chat','contact-k','route','telegram','sender alpha',5,'telegram:fixture','42','direct'),('fictional-other-owner','message-chat','message-k','route','telegram','sender beta',100,'telegram:fixture','43','direct'),('fictional-configured-owner','foreign-search','f','route','telegram','foreign sender',999,'telegram:foreign','44','direct');
      INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,sender,received_at,seen_at) VALUES
        (10,'fictional-other-owner','telegram','contact-old','contact-chat','alpha test','sender alpha',1,NULL),
        (11,'fictional-other-owner','telegram','contact-latest','contact-chat','latest body','sender alpha',5,5),
        (12,'fictional-other-owner','telegram','message-hit','message-chat','alpha test','sender beta',100,NULL),
        (13,'fictional-configured-owner','telegram','foreign-hit','foreign-search','alpha test','foreign sender',999,NULL);
      INSERT INTO contact_names(user_id,source,sender,name,is_explicit,updated_at) VALUES('fictional-other-owner','telegram','sender alpha','Explicit Alpha',1,5);
      INSERT INTO search_documents VALUES(100,'fictional-other-owner','contact-chat','contact',NULL,'alpha test'),(101,'fictional-other-owner','contact-chat','message',10,'alpha test'),(102,'fictional-other-owner','contact-chat','message',11,'latest body'),(103,'fictional-other-owner','message-chat','message',12,'alpha test'),(104,'fictional-configured-owner','foreign-search','message',13,'alpha test');
      INSERT INTO search_fts(rowid,text) SELECT id,text FROM search_documents;").unwrap();
    drop(db);
    let before=fs::read(&path).unwrap();
    let TransportRuntime::Read(runtime)=&transport.runtime else{panic!("fixture reader")};
    let (runtime,policy)=runtime.retained_pair();
    let headers=[("Authorization","Bearer fixture-primary-full"),("Host","127.0.0.1:8123")];
    let search=|path:&str|runtime.serve_stage_raw_request(policy,"GET",path,&headers);
    let exact=search("/v1/search?q=alpha+test&match_type=exact&limit=1&source=telegram&account_ref=telegram%3Afixture");
    assert_eq!(exact.status,200);assert_eq!(exact.body["scope"],"conversation");
    let hit=&exact.body["results"][0];
    assert_eq!(hit["id"],"contact-chat");assert_eq!(hit["display_name"],"Explicit Alpha");
    assert_eq!(hit["preview"],"latest body");assert_eq!(hit["match_message_id"],"contact-latest");
    assert_eq!(hit["match_field"],"contact");assert_eq!(hit["match_type"],"exact");assert_eq!(hit["unread_count"],1);
    assert_eq!(hit["analysis_policy"]["conversation_id"],"contact-chat");
    let next=search("/v1/search?q=alpha+test&match_type=exact&limit=1&offset=1");
    assert_eq!(next.status,200);assert_eq!(next.body["results"][0]["id"],"message-chat");
    assert_eq!(next.body["results"][0]["match_message_id"],"message-hit");
    let filtered=search("/v1/search?q=alpha+test&match_type=exact&limit=1&conversation_ids=message-chat");
    assert_eq!(filtered.body,json!({"results":[],"scope":"conversation"}));
    assert_eq!(search("/v1/search?q=alpha+test&match_type=fuzzy").body,json!({"results":[],"scope":"conversation"}));
    let fuzzy=search("/v1/search?q=alpga+test&match_type=fuzzy&limit=1");
    assert_eq!(fuzzy.status,200);assert_eq!(fuzzy.body["results"][0]["id"],"contact-chat");
    assert_eq!(fuzzy.body["results"][0]["match_type"],"fuzzy");
    assert_eq!(fuzzy.body["results"][0]["match_field"],"contact");
    assert_eq!(fuzzy.body["results"][0]["match_message_id"],"contact-latest");
    let fuzzy_next=search("/v1/search?q=alpga+test&match_type=fuzzy&limit=1&offset=1");
    assert_eq!(fuzzy_next.status,200);assert_eq!(fuzzy_next.body["results"][0]["id"],"message-chat");
    let all=search("/v1/search?q=alpha+test&match_type=all&limit=10");
    assert_eq!(all.status,200);assert_eq!(all.body["results"].as_array().unwrap().len(),2);
    assert_eq!(search("/v1/search?q=alpha+test&match_type=all&limit=1").status,200);
    assert_eq!(search("/v1/search?q=alpha+test&match_type=bad").status,400);
    assert_eq!(runtime.serve_stage_raw_request(policy,"GET","/v1/search?q=alpha&match_type=exact",&[("Authorization",AUTH),("Host","127.0.0.1:8123")]).status,403);
    assert_eq!(fs::read(&path).unwrap(),before);
}

#[test]
fn raw_primary_exact_id_search_reads_unindexed_live_rows_and_real_coverage() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','capability:read','1',0),('fictional-other-owner','capability:download','0',0)
        ON CONFLICT(user_id,key) DO UPDATE SET value=excluded.value;
        CREATE TABLE user_search_settings(user_id TEXT PRIMARY KEY,enabled INTEGER NOT NULL DEFAULT 0,qdrant_url TEXT NOT NULL DEFAULT '',qdrant_collection TEXT NOT NULL DEFAULT '',embedding_url TEXT NOT NULL DEFAULT '',embedding_model TEXT NOT NULL DEFAULT '',dimensions INTEGER NOT NULL DEFAULT 2048);
        INSERT INTO user_search_settings(user_id,enabled) VALUES('fictional-other-owner',0);
        CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
          ('fictional-other-owner','lookup-chat','k','route','sms','fixture sender',1,'sms:fixture','42','direct'),
          ('fictional-other-owner','other-chat','o','route','whatsapp','other sender',1,'whatsapp:fixture','43','direct'),
          ('fictional-configured-owner','foreign-chat','f','route','sms','foreign sender',1,'sms:foreign','44','direct');
        INSERT INTO contact_names(user_id,source,sender,name,is_explicit,updated_at) VALUES
          ('fictional-other-owner','sms','fixture sender','Fixture display',1,1);
        INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,body,sender,received_at) VALUES
          (10,'fictional-other-owner','sms','unindexed-message','lookup-chat','unindexed text','fixture sender',2),
          (11,'fictional-other-owner','sms','ambiguous','lookup-chat','sms text','fixture sender',1),
          (12,'fictional-other-owner','whatsapp','ambiguous','other-chat','other text','other sender',3),
          (13,'fictional-configured-owner','sms','foreign-id','foreign-chat','foreign text','foreign sender',4);
        INSERT INTO phone_conversation_aliases VALUES('fictional-other-owner','lookup-alias','lookup-chat');").unwrap();
    drop(db);
    let full="Authorization: Bearer fixture-primary-full\r\n";
    let search_with_headers=|headers:&str,arguments:serde_json::Value|{
        let body=json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"userio.channels.search","arguments":arguments}});
        primary_request(&transport,headers,&body,true)
    };
    let search=|arguments|search_with_headers(full,arguments);
    let conv_args=json!({"conversation_id":"lookup-alias","scope":"message","offset":7,"limit":1});
    let conv=search(conv_args.clone());
    assert_eq!(conv.status,200);
    let conv=&conv.body["result"]["structuredContent"];
    assert_eq!(conv["ok"],true);
    assert_eq!(conv["scope"],"conversation");
    assert_eq!(conv["mode_used"],"exact_id");
    assert_eq!(conv["next_offset"],8);
    assert_eq!(conv["semantic"],json!({"available":false,"enabled":false,"model":"","collection":"","dimensions":0}));
    assert_eq!(conv["coverage"]["text"]["messages"],3);
    assert_eq!(conv["coverage"]["text"]["conversations"],2);
    assert_eq!(conv["results"][0]["id"],"lookup-chat");
    assert_eq!(conv["results"][0]["display_name"],"Fixture display");
    assert_eq!(conv["results"][0]["match_message_id"],"unindexed-message");
    // Default MCP compaction removes match_body when identical to preview.
    // The full same-origin response still exposes both original fields.
    assert_eq!(conv["results"][0]["preview"],"unindexed text");
    assert!(conv["results"][0].get("match_body").is_none());
    let full_headers=format!("{full}Sec-Fetch-Site: same-origin\r\n");
    let full_conv=search_with_headers(&full_headers,conv_args);
    assert_eq!(full_conv.status,200);
    let full_hit=&full_conv.body["result"]["structuredContent"]["results"][0];
    assert_eq!(full_hit["id"],"lookup-chat");
    assert_eq!(full_hit["match_message_id"],"unindexed-message");
    assert_eq!(full_hit["preview"],"unindexed text");
    assert_eq!(full_hit["match_body"],"unindexed text");
    assert_eq!(conv["results"][0]["match_field"],"id");
    assert_eq!(conv["results"][0]["unread_count"],2);
    let msg=search(json!({"message_id":"unindexed-message"}));
    assert_eq!(msg.status,200);
    let msg=&msg.body["result"]["structuredContent"];
    assert_eq!(msg["scope"],"message");
    assert_eq!(msg["mode_used"],"exact_id");
    assert_eq!(msg["results"][0]["message_id"],"unindexed-message");
    assert_eq!(msg["results"][0]["snippet"],"unindexed text");
    assert_eq!(msg["results"][0]["match_type"],"exact");
    assert_eq!(search(json!({"message_id":"ambiguous"})).body["result"]["structuredContent"]["error"],"message_id is ambiguous; provide channel");
    assert_eq!(search(json!({"message_id":"ambiguous","channel":"sms"})).body["result"]["structuredContent"]["results"][0]["snippet"],"sms text");
    for args in [
        json!({"message_id":"foreign-id"}),
        json!({"conversation_id":"foreign-chat"}),
        json!({"conversation_id":"lookup-chat","account_ref":"sms:foreign"}),
        json!({"message_id":"unindexed-message","channel":"whatsapp"}),
        json!({"conversation_id":"lookup-alias","ignored_chats":["lookup-chat"]}),
        json!({"message_id":"unindexed-message","conversation_ids":["other-chat"]}),
    ] {
        let reply=search(args);
        assert_eq!(reply.status,200);
        assert_eq!(reply.body["result"]["structuredContent"]["results"],json!([]));
    }
}
