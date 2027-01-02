use super::*;

#[test]
fn actual_primary_channels_read_plain_stored_message_and_refusal() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE message_attachments (
        user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
        idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,
        filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
        transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
        PRIMARY KEY(user_id,source,message_id,idx));
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','same','own','route','sms','Own chat',2,'sms:10','p1'),
        ('fictional-configured-owner','same','foreign','route','sms','Foreign chat',999,'sms:10','p2');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_reply_to,provider_thread_id,provider_read,direction) VALUES
        ('fictional-other-owner','sms','one','same','sender','Own inbound',1,'','',0,'incoming'),
        ('fictional-other-owner','sms','out','same','sender','Own outbound',2,'opaque','thread',1,'outgoing'),
        ('fictional-configured-owner','sms','one','same','foreign','Foreign content',999,'','',0,'incoming'),
        ('fictional-configured-owner','sms','foreign-only','same','foreign','Foreign only',999,'','',0,'incoming'),
        ('fictional-other-owner','sms','reply','same','sender','Unresolved reply',3,'unverified-target','',0,'incoming'),
        ('fictional-other-owner','sms','attachment','same','sender','With attachment',4,'','',0,'outgoing'),
        ('fictional-other-owner','sms','ambiguous','same','sender','One source',5,'','',0,'outgoing'),
        ('fictional-other-owner','vk','ambiguous','same','sender','Another source',6,'','',0,'outgoing');
        INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename)
            VALUES('fictional-other-owner','sms','attachment',0,'image','image/png','not-read'),
                  ('fictional-configured-owner','sms','one',0,'image','image/png','foreign-not-read');").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |args: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.channels.read","arguments":args}})
    };
    let read = primary_request(
        &transport,
        good,
        &call(
            json!({"channel":"sms","message_id":" one ","include_images":"false","owner":"fictional-configured-owner"}),
        ),
        true,
    );
    assert_eq!(read.status, 200);
    assert_eq!(
        read.body["result"]["structuredContent"],
        json!({"ok":true,"message":{
        "source":"sms","message_id":"one","conversation_id":"same","sender":"sender","body":"Own inbound",
        "direction":"incoming","received_at":1.0,"seen_at":null,"edited_at":null,"provider_read":0,
        "provider_reply_to":"","provider_thread_id":""},"media_delivery":[],
        "warnings":["field owner is unknown and was ignored; known: channel, chat_id, message_id, before_id, history_limit, ignored_chats, include_images"]})
    );
    let outbound = primary_request(&transport, good, &call(json!({"message_id":"out"})), true);
    assert_eq!(outbound.status, 200);
    assert_eq!(
        outbound.body["result"]["structuredContent"]["message"]["body"],
        "Own outbound"
    );
    assert_eq!(
        outbound.body["result"]["structuredContent"]["message"]["provider_reply_to"],
        "opaque"
    );
    for (args, error) in [
        (json!({"message_id":"foreign-only"}), "message not found"),
        (
            json!({"message_id":"ambiguous"}),
            "message_id is ambiguous; provide channel",
        ),
        (
            json!({"message_id":"one","ignored_chats":[" same "]}),
            "chat not found",
        ),
        (
            json!({"message_id":"one","chat_id":"same"}),
            "provide exactly one of chat_id or message_id",
        ),
        (
            json!({"message_id":"one","include_images":null}),
            "include_images must be a boolean",
        ),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.body["result"]["structuredContent"],
            json!({"ok":false,"error":error})
        );
    }
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({"message_id":"one"})),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"],
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    for args in [
        json!({"message_id":"reply"}),
        json!({"message_id":"attachment"}),
        json!({"channel":"telegram","message_id":"one"}),
        json!({"channel":"max","message_id":"one"}),
        json!({"chat_id":"same"}),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(
            &transport,
            &headers,
            &call(json!({"message_id":"one"})),
            false,
        );
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn actual_primary_channels_read_attachment_metadata_opt_out_and_audio_only() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE message_attachments(
        user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
        idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,
        filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
        transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
        PRIMARY KEY(user_id,source,message_id,idx));
        INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','same','own','route','sms','Own chat',2,'sms:10','p1'),
        ('fictional-configured-owner','same','foreign','route','sms','Foreign chat',999,'sms:10','p2');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at) VALUES
        ('fictional-other-owner','sms','media','same','sender','Own media transcript',1),
        ('fictional-other-owner','sms','audio','same','sender','Own audio',2),
        ('fictional-configured-owner','sms','media','same','foreign','Foreign media',999);
        INSERT INTO message_attachments VALUES
        ('fictional-other-owner','sms','media',0,'Photo','image/png; a=b','image.png',42,'fixture-src','fixture-image','fixture-ref',NULL,NULL,NULL,NULL),
        ('fictional-other-owner','sms','media',1,'voice','audio/ogg','audio.ogg',17,NULL,NULL,NULL,' Own transcript ',NULL,'fixture-model','fixture-media-id'),
        ('fictional-other-owner','sms','media',2,'file','application/pdf','file.pdf',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL),
        ('fictional-other-owner','sms','audio',0,'','AUDIO/OGG','not-transcribed.ogg',NULL,NULL,NULL,NULL,'   ','queued',NULL,NULL),
        ('fictional-configured-owner','sms','media',0,'photo','image/png','foreign-do-not-read',NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |args: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.channels.read","arguments":args}})
    };
    let opted = primary_request(
        &transport,
        good,
        &call(json!({"message_id":"media","include_images":false})),
        true,
    );
    assert_eq!(opted.status, 200);
    let result = &opted.body["result"]["structuredContent"];
    assert_eq!(
        result["message"]["attachments"],
        json!([
            {"idx":0,"kind":"Photo","content_type":"image/png; a=b","filename":"image.png","size":42,"src":"fixture-src",
             "attachment_id":"fixture-image","provider_ref":"fixture-ref","transcript":null,"transcription_status":null,"transcription_model":null},
            {"idx":1,"kind":"voice","content_type":"audio/ogg","filename":"audio.ogg","size":17,"src":null,
             "attachment_id":null,"provider_ref":null,"transcript":" Own transcript ","transcription_status":null,
             "transcription_model":"fixture-model","provider_media_id":"fixture-media-id"},
            {"idx":2,"kind":"file","content_type":"application/pdf","filename":"file.pdf","size":null,"src":null,
             "attachment_id":null,"provider_ref":null,"transcript":null,"transcription_status":null,"transcription_model":null}
        ])
    );
    assert_eq!(
        result["media_delivery"],
        json!([
            {"message_id":"media","attachment_idx":1,"kind":"voice","file_ref":"sms:media","transcription_status":"completed",
             "transcript_available":true,"transcript_in_message_body":true,"audio_bytes_included":false,"ai_input":"transcript_only",
             "delivery_note":"В модель передан текст транскрипции; аудио не отправлено."},
            {"message_id":"media","attachment_idx":0,"kind":"photo","file_ref":"sms:media","image_included":false,
             "opted_out":true,"reason":"caller_opted_out"}
        ])
    );
    assert_eq!(opted.body["result"]["content"].as_array().unwrap().len(), 1);
    assert!(!opted.body.to_string().contains("foreign-do-not-read"));
    let audio = primary_request(&transport, good, &call(json!({"message_id":"audio"})), true);
    assert_eq!(audio.status, 200);
    assert_eq!(
        audio.body["result"]["structuredContent"]["media_delivery"],
        json!([
            {"message_id":"audio","attachment_idx":0,"kind":"audio","file_ref":"sms:audio","transcription_status":"queued",
             "transcript_available":false,"transcript_in_message_body":false,"audio_bytes_included":false,
             "ai_input":"audio_not_sent_and_not_transcribed","delivery_note":"Аудио не отправлено модели; транскрипции нет."}
        ])
    );
    let image = primary_request(&transport, good, &call(json!({"message_id":"media"})), true);
    assert!(matches!(image.status, 403 | 503));
    assert!(image.body.get("result").is_none());
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(
            &transport,
            &headers,
            &call(json!({"message_id":"media","include_images":false})),
            false,
        );
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn actual_primary_profile_share_list_preserves_full_profile_metadata_scope() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.profile_share.list","arguments":{"user_id":"fictional-configured-owner"}}});
    let before = fs::read(&path).unwrap();
    // Legacy lazily creates these tables; the readonly receiver never creates.
    let absent = primary_request(&transport, good, &call, true);
    assert_eq!(absent.status, 503);
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE profile_shares
        (id TEXT PRIMARY KEY, owner_id TEXT NOT NULL, grantee_id TEXT NOT NULL,
         account_ref TEXT NOT NULL, folder_id INTEGER NOT NULL, peers TEXT NOT NULL,
         created_at REAL NOT NULL, revoked_at REAL);
        INSERT INTO profile_shares VALUES
        ('incoming','third','fictional-other-owner','telegram:1',2,'never-return-incoming-peers',1,NULL),
        ('outgoing-revoked','fictional-other-owner','third','telegram:2',3,'never-return-revoked-peers',2,3),
        ('foreign','fictional-configured-owner','third','telegram:3',4,'never-return-foreign-peers',3,NULL),
        ('case-mismatch','FICTIONAL-OTHER-OWNER','third','telegram:4',5,'never-return-case-peers',4,NULL);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call, true);
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"],
        json!({
            "ok":true,"shares":[
                {"id":"incoming","owner_id":"third","grantee_id":"fictional-other-owner",
                "account_ref":"telegram:1","folder_id":2,"revoked_at":null},
                {"id":"outgoing-revoked","owner_id":"fictional-other-owner","grantee_id":"third",
                "account_ref":"telegram:2","folder_id":3,"revoked_at":3.0}
            ],"warnings":["field user_id is unknown and was ignored; known: "]
        })
    );
    assert!(!reply.body.to_string().contains("never-return"));
    // Legacy full-profile metadata list is independent of the read capability;
    // this principal may read only their own grant metadata, no peer contents.
    let own_disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\nSec-Fetch-Site: same-origin\r\n",
        &call,
        true,
    );
    assert_eq!(own_disabled.status, 200);
    assert_eq!(
        own_disabled.body["result"]["structuredContent"]["shares"],
        json!([
            {"id":"foreign","owner_id":"fictional-configured-owner","grantee_id":"third",
            "account_ref":"telegram:3","folder_id":4,"revoked_at":null}
        ])
    );
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call, false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    // A changed schema cannot be used to reinterpret owner/grantee equality.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "ALTER TABLE profile_shares RENAME TO old_shares;
       CREATE TABLE profile_shares (id TEXT PRIMARY KEY, owner_id TEXT NOT NULL COLLATE NOCASE,
         grantee_id TEXT NOT NULL, account_ref TEXT NOT NULL, folder_id INTEGER NOT NULL,
         peers TEXT NOT NULL, created_at REAL NOT NULL, revoked_at REAL);
       INSERT INTO profile_shares SELECT * FROM old_shares;",
    )
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let changed = primary_request(&transport, good, &call, true);
    assert_eq!(changed.status, 503);
    assert!(changed.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), before);
}


#[test]
fn actual_primary_literal_yandex_message_reads_only_exact_retained_source() {
    // Successfully selected absence defaults to [] in the actual legacy
    // ConnectorRegistry.from_environment. Invalid text and nonempty
    // registration do not establish that local fallback is safe.
    for (registry, local_fallback) in [
        (Some("[]"), true), (None, true),
        (Some("[{}]"), false), (Some(""), false),
        (Some("{"), false), (Some("{}"), false),
        (
            Some(r#"[{"user_id":"fictional-other-owner","account_ref":"yandex:fixture","adapter":"synthetic"}]"#),
            false,
        ),
    ] {
        let f=Fixture::new();
        let path=configured_fixture(&f,"native-yandex-literal-message.sqlite");
        let read=select_startup(|name|match name{
            "USERIO_DB_PATH"=>Some(path.as_os_str().to_owned()),
            "USERIO_RELEASE_FILE"|"USERIO_AI_MODEL"|"USERIO_AI_IMAGE_MODEL"=>None,
            _=>panic!("unexpected fictional selector"),
        }).unwrap();
        let auth=crate::auth_startup_config::fictional_auth_startup_with_messenger_registry("fictional-native-raw",registry).unwrap();
        let runtime=fictional_pair(read,auth).unwrap().open_combined_read_runtime().unwrap();
        let transport=NativeConfiguredMetadataTransport{runtime:TransportRuntime::Read(runtime)};
        let linked=add_primary_fixture(&path);
        let db=rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE message_attachments (
            user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
            idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,
            filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
            transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
            PRIMARY KEY(user_id,source,message_id,idx));
            INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
            ('fictional-other-owner','fixture-chat','own-yandex','route','yandex','fixture-sender',2,'yandex:fixture','fixture-peer'),
            ('fictional-configured-owner','other-chat','foreign-yandex','route','yandex','fixture-other',999,'yandex:other','foreign-peer'),
            ('fictional-other-owner','sms-chat','own-sms','route','sms','fixture-sms',2,'sms:fixture','sms-peer');
            INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,seen_at,provider_reply_to,provider_thread_id,provider_read,direction) VALUES
            ('fictional-other-owner','yandex','same','fixture-chat','fixture-sender','owner Yandex message',1.25,NULL,'','',0,'incoming'),
            ('fictional-configured-owner','yandex','same','other-chat','fixture-other','other Yandex message',99,NULL,'','',0,'incoming'),
            ('fictional-other-owner','sms','same','sms-chat','fixture-sms','owner SMS same ID',2,NULL,'','',0,'incoming'),
            ('fictional-other-owner','sms','wrong-source','sms-chat','fixture-sms','wrong source',3,NULL,'','',0,'incoming'),
            ('fictional-configured-owner','yandex','foreign-only','other-chat','fixture-other','foreign only',4,NULL,'','',0,'incoming'),
            ('fictional-other-owner','yandex','out','fixture-chat','fixture-sender','owner outbound',5,4,'opaque-reply','fixture-thread',1,'outgoing');
            INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename)
            VALUES('fictional-configured-owner','yandex','same',0,'image','image/png','foreign-fixture');").unwrap();
        drop(db);
        let before=fs::read(&path).unwrap();
        let good="Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
        let call=|args:serde_json::Value|json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
            "params":{"name":"userio.channels.read","arguments":args}});
        let cases:serde_json::Value=serde_json::from_str(include_str!("../../tests/fixtures/yandex_literal_message_read_v1.json")).unwrap();
        for case in cases.as_array().unwrap(){
            let headers=if case["owner"]=="fictional-disabled"{
                "Authorization: Bearer fixture-primary-read-disabled\r\nSec-Fetch-Site: same-origin\r\n"
            }else{good};
            let reply=primary_request(&transport,headers,&call(case["arguments"].clone()),true);
            if !local_fallback && case["owner"] != "fictional-disabled" {
                assert_eq!(reply.status, 503, "registry {registry:?}, case {case}");
                assert!(reply.body.get("result").is_none());
                continue;
            }
            assert_eq!(reply.status,200);
            let actual=&reply.body["result"]["structuredContent"];
            let expected=&case["expected"];
            assert_eq!(actual["ok"],expected["ok"]);
            if expected["ok"]==true {
                assert_eq!(actual["message"],expected["message"]);
                assert_eq!(actual["media_delivery"],json!([]));
            }else{
                // Preserve the existing native plain-message error envelope;
                // the legacy outer next_step advice is not a content grant.
                assert_eq!(actual["error"],expected["error"]);
                assert!(actual["message"].is_null());
            }
        }
        let chat=primary_request(&transport,good,&call(json!({"channel":"yandex","chat_id":"fixture-chat","include_images":false})),true);
        assert!(matches!(chat.status,403|503));
        for headers in [
            format!("Authorization: Bearer {linked}\r\n"),
            "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
            "Authorization: Bearer fictional-native-raw\r\n".to_owned(),
        ]{
            let reply=primary_request(&transport,&headers,&call(json!({"channel":"yandex","message_id":"same","include_images":false})),true);
            assert!(matches!(reply.status,403|503));
            assert!(reply.body.get("result").is_none());
        }
        drop(transport);
        assert_eq!(fs::read(&path).unwrap(),before);
    }
}
