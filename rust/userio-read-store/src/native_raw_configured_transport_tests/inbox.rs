use super::*;

#[test]
fn actual_primary_inbox_bounded_owner_page_and_unresolved_reply_refusal() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own alpha',2,'telegram:10','p1'),
        ('fictional-other-owner','older','older','route','telegram','Own older',1,'telegram:10','p2'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign same id',999,'telegram:10','p4');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_reply_to,provider_read,seen_at) VALUES
        ('fictional-other-owner','telegram','new','same','sender','Own new',30,'',0,40),
        ('fictional-other-owner','telegram','old','older','sender','Own old',10,'',NULL,NULL),
        ('fictional-other-owner','telegram','seen','same','sender','Read content',50,'',1,NULL),
        ('fictional-configured-owner','telegram','new','same','foreign','Foreign content',999,'',0,NULL);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.inbox.list_new","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"channel":"telegram","user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"],
        json!({"ok":true,"messages":[
        {"source":"telegram","message_id":"new","sender":"sender","body":"Own new","received_at":30.0,"conversation_id":"same","identity_id":null},
        {"source":"telegram","message_id":"old","sender":"sender","body":"Own old","received_at":10.0,"conversation_id":"older","identity_id":null}
    ],"warnings":["field user_id is unknown and was ignored; known: limit, channel, ignored_chats"]})
    );
    for args in [
        json!({"limit":"1","ignored_chats":["same"]}),
        json!({"limit":0}),
        json!({"channel":"matrix"}),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.body["result"]["structuredContent"],
            json!({"ok":true,"messages":[]})
        );
    }
    for args in [json!({"limit":-1}), json!({"limit":101})] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 403);
        assert!(reply.body.get("result").is_none());
    }
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({})),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["result"]["structuredContent"],
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call(json!({})), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE messages SET provider_reply_to='existing-target' WHERE user_id='fictional-other-owner' AND message_id='new';").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"ignored_chats":["same"]})),
        true,
    );
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"]["messages"][0]["message_id"],
        "old"
    );
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn actual_primary_inbox_nonmax_reply_requires_exact_current_task_scope_schema() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(include_str!(
        "../../tests/fixtures/mcp_inbox_verified_reply_schema.sql"
    ))
    .unwrap();
    db.execute_batch(
        "CREATE TABLE message_attachments (
        user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
        idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,
        filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
        transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,
        PRIMARY KEY(user_id,source,message_id,idx));",
    )
    .unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','scoped','own','route','telegram','Own scoped',2,'telegram:10','p1'),
        ('fictional-other-owner','orphan','orphan','route','telegram','Own orphan',1,'telegram:10','p2'),
        ('fictional-other-owner','max','max','route','max','Own max',1,'max:10','p3');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_reply_to,provider_read) VALUES
        ('fictional-other-owner','telegram','scoped-reply','scoped','sender','Own scoped reply',30,'target',0),
        ('fictional-other-owner','telegram','orphan-reply','orphan','sender','Own orphan reply',10,'target',0),
        ('fictional-other-owner','max','max-reply','max','sender','Own max reply',5,'target',0);
        INSERT INTO task_mandates(user_id,id,issuer_user_id,task_id,actor_id,account_ref,channel,recipient_ids_json,purpose,max_sends,version,policy_hash,created_at,expires_at) VALUES
        ('fictional-other-owner','m','fictional-other-owner','task','actor','telegram:10','telegram','[]','toy',1,2,'hash',1,99),
        ('fictional-configured-owner','m','fictional-configured-owner','foreign-task','foreign-actor','telegram:10','telegram','[]','toy',1,2,'hash',1,99);
        INSERT INTO task_mandate_operations VALUES
        ('fictional-other-owner','m','op',2,'op-hash','{}','prepared',1),
        ('fictional-configured-owner','m','op',2,'op-hash','{}','prepared',1);
        INSERT INTO task_contact_identity_bindings VALUES
        ('fictional-other-owner','bind','task','actor','proj','ns','rec','contact','telegram','telegram:10','p1','user','end','scoped','identity-hash',1),
        ('fictional-configured-owner','bind','foreign-task','foreign-actor','proj','ns','rec','contact','telegram','telegram:10','p2','user','end','orphan','identity-hash',1);
        INSERT INTO task_contact_qualifications(user_id,id,task_id,actor_id,project_id,catalog_namespace,catalog_record_id,catalog_contact_id,catalog_revision,contact_version,provider,account_ref,peer_id,peer_kind,endpoint_id,conversation_id,identity_binding_id,binding_hash,expires_at,created_at) VALUES
        ('fictional-other-owner','q','task','actor','proj','ns','rec','contact','rev','v','telegram','telegram:10','p1','user','end','scoped','bind','binding-hash',99,1),
        ('fictional-configured-owner','q','foreign-task','foreign-actor','proj','ns','rec','contact','rev','v','telegram','telegram:10','p2','user','end','orphan','bind','binding-hash',99,1);
        INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at) VALUES
        ('fictional-other-owner','d','scoped','toy','pending',1),
        ('fictional-configured-owner','d','orphan','toy','pending',1);
        INSERT INTO task_mandate_draft_claims VALUES
        ('fictional-other-owner','d','m','op','q','op-hash','binding-hash',1),
        ('fictional-configured-owner','d','m','op','q','op-hash','binding-hash',1);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.inbox.list_new","arguments":arguments}})
    };
    let reply = primary_request(&transport, good, &call(json!({"channel":"telegram"})), true);
    assert_eq!(reply.status, 200);
    let messages = &reply.body["result"]["structuredContent"]["messages"];
    assert_eq!(messages[0]["message_id"], "scoped-reply");
    assert_eq!(
        messages[0]["task_reply_association"],
        json!({"status":"unresolved","reason":"no_exact_replied_to_operation"})
    );
    assert_eq!(messages[1]["message_id"], "orphan-reply");
    assert_eq!(
        messages[1]["task_reply_association"],
        json!({"status":"denied","reason":"orphan_reply_target"})
    );
    assert!(!messages.to_string().contains("foreign"));
    let read = |id: &str| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.channels.read","arguments":{"message_id":id}}})
    };
    for message in messages.as_array().unwrap() {
        let id = message["message_id"].as_str().unwrap();
        let reply = primary_request(&transport, good, &read(id), true);
        assert_eq!(reply.status, 200);
        let selected = &reply.body["result"]["structuredContent"]["message"];
        assert_eq!(selected["message_id"], id);
        assert_eq!(
            selected["task_reply_association"],
            message["task_reply_association"]
        );
        assert!(!selected.to_string().contains("foreign"));
    }
    let unavailable = primary_request(&transport, good, &read("max-reply"), true);
    assert!(matches!(unavailable.status, 403 | 503));
    assert!(unavailable.body.get("result").is_none());

    let reply = primary_request(&transport, good, &call(json!({"channel":"max"})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    let refused = primary_request(
        &transport,
        &format!("Authorization: Bearer {linked}\r\n"),
        &call(json!({"channel":"telegram"})),
        false,
    );
    assert!(matches!(refused.status, 403 | 503));
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE task_mandate_draft_claims RENAME TO old_claims;
        CREATE TABLE task_mandate_draft_claims(user_id TEXT COLLATE NOCASE NOT NULL,draft_id TEXT NOT NULL,mandate_id TEXT NOT NULL,operation_id TEXT NOT NULL,qualification_id TEXT NOT NULL,operation_hash TEXT NOT NULL,binding_hash TEXT NOT NULL,created_at REAL NOT NULL,PRIMARY KEY(user_id,draft_id));").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({"channel":"telegram"})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    let refused = primary_request(&transport, good, &read("scoped-reply"), true);
    assert!(matches!(refused.status, 403 | 503));
    assert!(refused.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn actual_primary_inbox_max_exact_receipt_link_and_mirror_refusal() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(include_str!(
        "../../tests/fixtures/mcp_inbox_verified_reply_schema.sql"
    ))
    .unwrap();
    db.execute_batch(include_str!(
        "../../tests/fixtures/mcp_inbox_verified_max_rows.sql"
    ))
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.inbox.list_new","arguments":{"channel":"max"}}});
    let reply = primary_request(&transport, good, &call, true);
    assert_eq!(reply.status, 200);
    let body = &reply.body["result"]["structuredContent"];
    assert_eq!(body["messages"].as_array().unwrap().len(), 1);
    assert_eq!(body["messages"][0]["message_id"], "max:fixture|200:92002");
    assert_eq!(
        body["messages"][0]["task_reply_association"],
        json!({
        "status":"linked","reason":"exact_replied_to_operation","task_id":"task-max",
        "operation_id":"fixture-operation-0001","contact_id":"contact-max","source_namespace":"namespace-max",
        "source_id":"source-max","provider_message_id":"92001"})
    );
    assert!(!body.to_string().contains("foreign"));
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
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE messages SET body='mismatched mirror' WHERE user_id='fictional-other-owner' AND message_id='max:fixture|200:92001'").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call, true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    assert_eq!(fs::read(&path).unwrap(), changed);
    // Keep a valid canonical operation and exact full mirror, but exceed
    // the legacy hydrated body limit by exactly one Unicode codepoint.
    use sha2::{Digest, Sha256};
    let db = rusqlite::Connection::open(&path).unwrap();
    let owner = "fictional-other-owner";
    let long_body = "я".repeat(65_537);
    let operation_json: String = db
        .query_row(
            "SELECT operation_json FROM task_mandate_operations WHERE user_id=?1",
            [owner],
            |r| r.get(0),
        )
        .unwrap();
    let mut op: std::collections::BTreeMap<String, serde_json::Value> =
        serde_json::from_str(&operation_json).unwrap();
    op.insert(
        "content_sha256".into(),
        json!(format!("{:x}", Sha256::digest(long_body.as_bytes()))),
    );
    let canonical = serde_json::to_string(&op).unwrap();
    let digest = format!("{:x}", Sha256::digest(canonical.as_bytes()));
    db.execute(
        "UPDATE task_mandate_operations SET operation_json=?1,operation_hash=?2 WHERE user_id=?3",
        rusqlite::params![canonical, digest, owner],
    )
    .unwrap();
    db.execute(
        "UPDATE task_mandate_draft_claims SET operation_hash=?1 WHERE user_id=?2",
        rusqlite::params![digest, owner],
    )
    .unwrap();
    db.execute(
        "UPDATE drafts SET body=?1 WHERE user_id=?2",
        rusqlite::params![long_body, owner],
    )
    .unwrap();
    db.execute(
        "UPDATE messages SET body=?1 WHERE user_id=?2 AND message_id='max:fixture|200:92001'",
        rusqlite::params![long_body, owner],
    )
    .unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call, true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn actual_primary_unread_resource_is_plain_owner_read_not_tool_association() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own chat',2,'telegram:10','p1'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign chat',999,'telegram:10','p2');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_reply_to,provider_read) VALUES
        ('fictional-other-owner','telegram','one','same','sender','Own unread reply',1,'unverified-target',0),
        ('fictional-other-owner','telegram','seen','same','sender','Read content',2,'',1),
        ('fictional-configured-owner','telegram','one','same','foreign','Foreign content',999,'',0);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |uri: &str| json!({"jsonrpc":"2.0","id":9,"method":"resources/read","params":{"uri":uri,"user_id":"fictional-configured-owner"}});
    let reply = primary_request(&transport, good, &call("userio://inbox/unread"), true);
    assert_eq!(reply.status, 200);
    let content = &reply.body["result"]["contents"][0];
    assert_eq!(content["uri"], "userio://inbox/unread");
    assert_eq!(content["mimeType"], "application/json");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(content["text"].as_str().unwrap()).unwrap(),
        json!({"messages":[
            {"source":"telegram","message_id":"one","sender":"sender","body":"Own unread reply","received_at":1.0,"conversation_id":"same","identity_id":null}
        ]})
    );
    assert!(reply.body["result"]["structuredContent"].is_null());
    let modern=primary_request(&transport,&format!("{good}MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: resources/read\r\nMcp-Name: userio://inbox/unread\r\nContent-Type: application/json\r\n"),&call("userio://inbox/unread"),true);
    assert_eq!(modern.status, 200);
    assert_eq!(modern.body["result"]["resultType"], "complete");
    assert_eq!(
        modern.body["result"]["contents"],
        reply.body["result"]["contents"]
    );
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call("userio://inbox/unread"),
        true,
    );
    assert_eq!(disabled.status, 200);
    assert_eq!(
        disabled.body["error"],
        json!({"code":-32003,"message":"read capability disabled"})
    );
    assert!(disabled.body.get("result").is_none());
    for uri in [
        "userio://accounts",
        "userio://conversations/",
        "userio://inbox/unread/",
        "USERIO://inbox/unread",
    ] {
        let reply = primary_request(&transport, good, &call(uri), true);
        assert_eq!(reply.status, 403);
        assert!(reply.body.get("result").is_none());
    }
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport, &headers, &call("userio://inbox/unread"), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    drop(transport);
}
