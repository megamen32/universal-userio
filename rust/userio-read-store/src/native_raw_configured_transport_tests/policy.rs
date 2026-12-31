use super::*;

#[test]
fn actual_primary_exclusions_list_same_owner_orphans_and_refusal() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
          ('fictional-other-owner','same','own','route','telegram','Own chat',1,'telegram:10','peer1'),
          ('fictional-configured-owner','same','foreign','route','telegram','Foreign same id',999,'telegram:10','peer2'),
          ('fictional-configured-owner','orphan','foreign-orphan','route','telegram','Foreign orphan',999,'telegram:10','peer3');
         INSERT INTO workspace_exclusions(user_id,conversation_id,source,reason,created_at,updated_at) VALUES
          ('fictional-other-owner','same','telegram','Own reason',1,5),
          ('fictional-other-owner','orphan','sms','Own orphan',2,9),
          ('fictional-configured-owner','same','telegram','Foreign reason',1,99);"
    ).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.exclusions.list","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"],
        json!({"ok":true,"exclusions":[
        {"conversation_id":"orphan","source":"sms","chat_name":null,"reason":"Own orphan","created_at":2.0,"updated_at":9.0},
        {"conversation_id":"same","source":"telegram","chat_name":"Own chat","reason":"Own reason","created_at":1.0,"updated_at":5.0}
    ],"warnings":["field user_id is unknown and was ignored; known: "]})
    );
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
    db.execute_batch("ALTER TABLE workspace_exclusions RENAME TO old_workspace_exclusions;
        CREATE TABLE workspace_exclusions(user_id TEXT COLLATE NOCASE NOT NULL,conversation_id TEXT NOT NULL,source TEXT NOT NULL,reason TEXT NOT NULL DEFAULT '',created_at REAL NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,conversation_id));").unwrap();
    drop(db);
    let modified = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), modified);
}

#[test]
fn actual_primary_workspace_policy_get_own_defaults_revision_and_refusals() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO workspace_policy_defaults(user_id,conversation_kind,enabled,updated_at) VALUES
        ('fictional-other-owner','direct',0,1),('fictional-other-owner','group',1,1),
        ('fictional-configured-owner','direct',1,99),('fictional-configured-owner','channel',1,99);
        INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','workspace_policy_revision','7',1),('fictional-configured-owner','workspace_policy_revision','99',99);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.policy.get","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"],
        json!({"ok":true,"defaults":{
        "direct":false,"group":true,"channel":false,"unknown":false,"telegram_bot":false},"revision":7,
        "warnings":["field user_id is unknown and was ignored; known: "]})
    );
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
    db.execute_batch("DELETE FROM workspace_policy_defaults WHERE user_id='fictional-other-owner';
        DELETE FROM user_preferences WHERE user_id='fictional-other-owner' AND key='workspace_policy_revision';").unwrap();
    drop(db);
    let reply = primary_request(&transport, good, &call(json!({})), true);
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.body["result"]["structuredContent"],
        json!({"ok":true,"defaults":{
        "direct":true,"group":false,"channel":false,"unknown":false,"telegram_bot":false},"revision":0})
    );
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE workspace_policy_defaults RENAME TO old_workspace_policy_defaults;
        CREATE TABLE workspace_policy_defaults(user_id TEXT COLLATE NOCASE NOT NULL,conversation_kind TEXT NOT NULL,enabled INTEGER NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,conversation_kind));").unwrap();
    drop(db);
    let modified = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), modified);
}

#[test]
fn actual_primary_workspace_policy_evaluate_owner_alias_and_refusals() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own chat',1,'telegram:10','p1','direct'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign same id',99,'telegram:10','p2','direct'),
        ('fictional-configured-owner','foreign-only','foreign-only','route','telegram','Foreign only',99,'telegram:10','p3','direct');
        INSERT INTO phone_conversation_aliases(user_id,old_id,canonical_id) VALUES
        ('fictional-other-owner','old','same'),('fictional-configured-owner','old','foreign-only'),
        ('fictional-other-owner','chain','old');
        INSERT INTO workspace_chat_rules(user_id,conversation_id,action,reason,created_at,updated_at) VALUES
        ('fictional-configured-owner','same','ignore','Foreign rule',1,99);
        INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','workspace_policy_revision','7',1),('fictional-configured-owner','workspace_policy_revision','99',99);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.policy.evaluate","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"conversation_id":" old\u{1c} ","user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    let body = &reply.body["result"]["structuredContent"];
    assert_eq!(body["ok"], true);
    assert_eq!(body["chat"]["conversation_id"], "same");
    assert_eq!(body["chat"]["chat_name"], "Own chat");
    assert_eq!(body["chat"]["allowed"], true);
    assert_eq!(body["chat"]["policy_revision"], 7);
    assert_eq!(
        body["warnings"],
        json!(["field user_id is unknown and was ignored; known: conversation_id"])
    );
    assert!(!body.to_string().contains("Foreign"));
    for (id, error) in [
        (json!("foreign-only"), "conversation not found"),
        (json!("chain"), "conversation not found"),
        (
            json!(" "),
            "field conversation_id: expected a required value",
        ),
        (
            json!(null),
            "field conversation_id: expected a required value",
        ),
        (
            json!("x".repeat(129)),
            "conversation_id must be at most 128 characters",
        ),
    ] {
        let reply = primary_request(&transport, good, &call(json!({"conversation_id":id})), true);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.body["result"]["structuredContent"],
            json!({"ok":false,"error":error})
        );
    }
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({"conversation_id":"same"})),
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
        let reply = primary_request(
            &transport,
            &headers,
            &call(json!({"conversation_id":"same"})),
            false,
        );
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE phone_conversation_aliases RENAME TO old_aliases;
        CREATE TABLE phone_conversation_aliases(user_id TEXT COLLATE NOCASE NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,PRIMARY KEY(user_id,old_id));").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"conversation_id":"same"})),
        true,
    );
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn actual_primary_workspace_policy_chat_list_scoped_filters_and_refusals() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own alpha',2,'telegram:10','p1','direct'),
        ('fictional-other-owner','own-beta','beta','route','sms','Own beta',1,'sms:10','p2','group'),
        ('fictional-other-owner','old-alias','old','route','telegram','Own alias',99,'telegram:10','p3','direct'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign same id',999,'telegram:10','p4','direct'),
        ('fictional-configured-owner','foreign-only','foreign-only','route','telegram','Foreign only',999,'telegram:10','p5','direct');
        INSERT INTO phone_conversation_aliases VALUES('fictional-other-owner','old-alias','same');
        INSERT INTO workspace_chat_rules(user_id,conversation_id,action,reason,created_at,updated_at) VALUES
        ('fictional-other-owner','own-beta','allow','Own rule',1,2),('fictional-configured-owner','same','ignore','Foreign rule',1,99);
        INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES
        ('fictional-other-owner','workspace_policy_revision','7',1),('fictional-configured-owner','workspace_policy_revision','99',99);").unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.policy.chats.list","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    let body = &reply.body["result"]["structuredContent"];
    assert_eq!(body["revision"], 7);
    assert_eq!(body["chats"].as_array().unwrap().len(), 2);
    assert_eq!(body["chats"][0]["conversation_id"], "same");
    assert_eq!(body["chats"][0]["chat_name"], "Own alpha");
    assert_eq!(body["chats"][1]["conversation_id"], "own-beta");
    assert_eq!(body["chats"][1]["allowed"], true);
    assert!(body["chats"][0].get("policy_revision").is_none());
    assert_eq!(body["warnings"],json!(["field user_id is unknown and was ignored; known: source, account_ref, peer_id, conversation_kind, action, query, limit, offset"]));
    assert!(!body.to_string().contains("Foreign") && !body.to_string().contains("old-alias"));
    for (args, id) in [
        (
            json!({"query":"Own beta","action":"allow","limit":"1"}),
            "own-beta",
        ),
        (
            json!({"source":"telegram","account_ref":"telegram:10","peer_id":"p1"}),
            "same",
        ),
        (json!({"limit":1,"offset":1}), "own-beta"),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 200);
        let body = &reply.body["result"]["structuredContent"];
        assert_eq!(body["revision"], 7);
        assert_eq!(body["chats"].as_array().unwrap().len(), 1);
        assert_eq!(body["chats"][0]["conversation_id"], id);
    }
    let empty = primary_request(
        &transport,
        good,
        &call(json!({"account_ref":"foreign-nonexistent"})),
        true,
    );
    assert_eq!(
        empty.body["result"]["structuredContent"],
        json!({"ok":true,"chats":[],"revision":7})
    );
    for (args, error) in [
        (json!({"limit":0}), "limit must be between 1 and 200"),
        (json!({"limit":201}), "limit must be between 1 and 200"),
        (json!({"limit":null}), "limit must be between 1 and 200"),
        (json!({"offset":-1}), "offset must be between 0 and 100000"),
        (
            json!({"offset":100001}),
            "offset must be between 0 and 100000",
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
    db.execute_batch("ALTER TABLE workspace_chat_rules RENAME TO old_rules;
        CREATE TABLE workspace_chat_rules(user_id TEXT COLLATE NOCASE NOT NULL,conversation_id TEXT NOT NULL,action TEXT NOT NULL,reason TEXT NOT NULL DEFAULT '',created_at REAL NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,conversation_id));").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}
