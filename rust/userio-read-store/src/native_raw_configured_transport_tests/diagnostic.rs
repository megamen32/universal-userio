use super::*;

#[test]
fn raw_diagnostic_get_matches_virtual_legacy_tail_no_effects() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(include_str!(
        "../../tests/fixtures/diagnostic_chat_read.sql"
    ))
    .unwrap();
    db.execute_batch("CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,body TEXT,status TEXT,
      created_at REAL,outbox_receipt TEXT,sending_at REAL,delivery_state TEXT,delivery_attempts INTEGER,
      delivery_next_check_at REAL,delivery_last_checked_at REAL,delivery_reason TEXT,delivery_evidence_json TEXT);
      CREATE TABLE draft_context_snapshots(user_id TEXT,conversation_id TEXT,draft_id TEXT,context_json TEXT);
      CREATE TABLE workspace_triage(user_id TEXT,selected_draft_id TEXT,send_state TEXT);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let TransportRuntime::Read(runtime) = &transport.runtime else {
        panic!("fixture reader")
    };
    let (runtime, policy) = runtime.retained_pair();
    let get = |target: &str, headers: &str| {
        assert!(configured_metadata_target_supported(target));
        let raw = request(&transport, "GET", target, headers).unwrap();
        let pairs: Vec<_> = raw.head.header_pairs().collect();
        runtime.serve_stage_raw_request(policy, raw.head.method(), raw.head.raw_target(), &pairs)
    };
    let own = "Authorization: Bearer fixture-primary-full\r\n";
    let target =
        "/v1/diagnostic/chat?conversation_id=fixture-virtual&user_id=fictional-configured-owner";
    let reply = get(target, own);
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body["title"], "Virtual fixture title");
    assert_eq!(reply.body["actor_ref"], "opaque-fixture-actor");
    assert_eq!(reply.body["actor_ref_is_authority"], false);
    assert_eq!(reply.body["external_actions"], 0);
    assert_eq!(reply.body["truncated"], true);
    assert_eq!(
        reply.body["conversation"],
        json!({
            "id":"fixture-virtual","route_id":"diagnostic","response_mode":"approve",
            "identity_id":null,"source":"diagnostic","sender":"fixture-sender","account_ref":"diagnostic",
            "peer_id":"fixture-virtual","conversation_kind":"unknown","display_name":"Virtual display","drafts":[]
        })
    );
    let messages = reply.body["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 200);
    assert_eq!(
        messages[0],
        json!({
            "user_id":"fictional-other-owner","source":"diagnostic","message_id":"fixture-message-997",
            "conversation_id":"fixture-virtual","sender":"fixture-sender","body":"Fixture virtual body 2",
            "direction":"incoming","received_at":1.0,"seen_at":null,"sender_is_bot":0,"edited_at":null,
            "provider_reply_to":"","provider_thread_id":"","provider_read":null,"deleted_at":null,"outbox_receipt":""
        })
    );
    assert_eq!(messages[199]["body"], "Fixture virtual body 201");
    assert!(messages
        .iter()
        .all(|m| m["user_id"] == "fictional-other-owner"));
    for target in [
        "/v1/diagnostic/chat",
        "/v1/diagnostic/chat?conversation_id=fixture-ordinary",
        "/v1/diagnostic/chat?conversation_id=fixture-foreign-only",
    ] {
        let reply = get(target, own);
        assert_eq!(
            (reply.status, reply.body),
            (404, json!({"error":"'diagnostic_chat_not_found'"}))
        );
    }
    let reply = get(target, "Authorization: Bearer fixture-primary-readonly\r\n");
    assert_eq!(
        (reply.status, reply.body),
        (403, json!({"error":"read_only_token"}))
    );
    let configured = format!("Authorization: {AUTH}\r\n");
    let reply = get(target, &configured);
    assert_eq!(
        (reply.status, reply.body),
        (403, json!({"error":"read_capability_disabled"}))
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner'
      AND key='capability:read'",
    )
    .unwrap();
    drop(db);
    let configured_before = fs::read(&path).unwrap();
    let reply = get(target, &configured);
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body["title"], "Foreign title");
    assert_eq!(reply.body["messages"].as_array().unwrap().len(), 1);
    assert_eq!(reply.body["messages"][0]["body"], "foreign-body");
    assert_eq!(fs::read(&path).unwrap(), configured_before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at)
      VALUES('fictional-other-owner','fixture-expired','fixture-virtual','synthetic draft','proposed',1)").unwrap();
    drop(db);
    let stale = fs::read(&path).unwrap();
    assert_eq!(get(target, own).status, 503);
    assert_eq!(fs::read(&path).unwrap(), stale);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("DELETE FROM drafts WHERE id='fixture-expired'")
        .unwrap();
    db.execute_batch("INSERT INTO diagnostic_chats VALUES ('fictional-other-owner','fixture-ordinary',
        'fixture-corrupt-id','fixture-corrupt-actor','mislabeled ordinary','fixture-corrupt-hash');").unwrap();
    drop(db);
    let corrupt = fs::read(&path).unwrap();
    assert_eq!(
        get("/v1/diagnostic/chat?conversation_id=fixture-ordinary", own).status,
        404
    );
    assert_eq!(fs::read(&path).unwrap(), corrupt);
}

#[test]
fn raw_primary_diagnostic_read_uses_same_owned_virtual_projection_and_refusals() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(include_str!("../../tests/fixtures/diagnostic_chat_read.sql")).unwrap();
    db.execute_batch("CREATE TABLE drafts(user_id TEXT,id TEXT,conversation_id TEXT,body TEXT,status TEXT,
      created_at REAL,outbox_receipt TEXT,sending_at REAL,delivery_state TEXT,delivery_attempts INTEGER,
      delivery_next_check_at REAL,delivery_last_checked_at REAL,delivery_reason TEXT,delivery_evidence_json TEXT);
      CREATE TABLE draft_context_snapshots(user_id TEXT,conversation_id TEXT,draft_id TEXT,context_json TEXT);
      CREATE TABLE workspace_triage(user_id TEXT,selected_draft_id TEXT,send_state TEXT);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |cid: &str| json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.diagnostic.get","arguments":{"conversation_id":cid}}});
    let own = primary_request(&transport,good,&call("fixture-virtual"),true);
    assert_eq!(own.status,200);
    let body = &own.body["result"]["structuredContent"];
    assert_eq!(body["ok"],true);
    assert_eq!(body["title"],"Virtual fixture title");
    assert_eq!(body["actor_ref_is_authority"],false);
    assert_eq!(body["external_actions"],0);
    assert_eq!(body["truncated"],true);
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages.len(),200);
    assert_eq!(messages[199]["body"],"Fixture virtual body 201");
    assert!(messages.iter().all(|m| m["user_id"]=="fictional-other-owner"));
    for cid in ["","fixture-ordinary","fixture-foreign-only"] {
        let reply = primary_request(&transport,good,&call(cid),true);
        assert_eq!(reply.status,200);
        assert_eq!(reply.body["result"]["structuredContent"],json!({
            "ok":false,"error":"diagnostic_chat_not_found",
            "next_step":"Fix the reported argument and call the same tool again.","retry_allowed":true}));
    }
    let configured = format!("Authorization: {AUTH}\r\nSec-Fetch-Site: same-origin\r\n");
    let disabled = json!({"ok":false,"error":"read_capability_disabled",
        "next_step":"Use an account or token with the required permission.","retry_allowed":false});
    for headers in [
        configured.as_str(),
        "Authorization: Bearer fixture-primary-read-disabled\r\nSec-Fetch-Site: same-origin\r\n",
    ] {
        let reply = primary_request(&transport,headers,&call("fixture-virtual"),true);
        assert_eq!(reply.body["result"]["structuredContent"],disabled);
    }
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport,&headers,&call("fixture-virtual"),false);
        assert!(matches!(reply.status,403|503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(),before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner'
      AND key='capability:read'").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let own = primary_request(&transport,&configured,&call("fixture-virtual"),true);
    assert_eq!(own.body["result"]["structuredContent"]["title"],"Foreign title");
    assert_eq!(own.body["result"]["structuredContent"]["messages"][0]["body"],"foreign-body");
    assert_eq!(fs::read(&path).unwrap(),before);
}
