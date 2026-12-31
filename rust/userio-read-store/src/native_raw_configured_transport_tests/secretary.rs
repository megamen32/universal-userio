use super::*;

#[test]
fn actual_primary_claim_log_positive_event_owner_scope_and_refusals() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE workspace_claims (
            user_id TEXT NOT NULL,event_seq INTEGER NOT NULL,
            worker_id TEXT NOT NULL,lease_token_hash TEXT NOT NULL,
            status TEXT NOT NULL,lease_expires_at REAL NOT NULL,
            attempts INTEGER NOT NULL DEFAULT 1,claimed_at REAL NOT NULL,
            updated_at REAL NOT NULL,completed_at REAL,last_error TEXT,
            PRIMARY KEY(user_id,event_seq));
         CREATE INDEX workspace_claims_user_status_idx ON workspace_claims(user_id,status,lease_expires_at,event_seq);
         CREATE TABLE workspace_claim_log (
            id INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,event_seq INTEGER NOT NULL,
            worker_id TEXT NOT NULL,action TEXT NOT NULL,at REAL NOT NULL,detail TEXT);
         CREATE INDEX workspace_claim_log_event_idx ON workspace_claim_log(user_id,event_seq,id);
         INSERT INTO workspace_claims VALUES
          ('fictional-other-owner',7,'own-worker','never-output','claimed',50.5,2,1.25,9.5,NULL,NULL),
          ('fictional-configured-owner',7,'foreign-worker','never-output','completed',99,1,1,9,10,'foreign error'),
          ('fictional-configured-owner',8,'foreign-only','never-output','completed',99,1,1,9,10,NULL);
         INSERT INTO workspace_claim_log VALUES
          (5,'fictional-other-owner',7,'own-worker','renew',9.5,NULL),
          (1,'fictional-other-owner',7,'own-worker','claim',1.25,'own detail'),
          (3,'fictional-configured-owner',7,'foreign-worker','complete',10,'foreign detail'),
          (9,'fictional-other-owner',8,'orphan','fail',4,'orphan detail');"
    ).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.claim_log","arguments":arguments}})
    };
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"event_seq":"7","user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    let body = &reply.body["result"]["structuredContent"];
    assert_eq!(
        body["claim"],
        json!({"event_seq":7,"worker_id":"own-worker","status":"claimed","lease_expires_at":50.5,"attempts":2,"claimed_at":1.25,"updated_at":9.5,"completed_at":null,"last_error":null})
    );
    assert_eq!(
        body["log"],
        json!([
            {"id":1,"event_seq":7,"worker_id":"own-worker","action":"claim","at":1.25,"detail":"own detail"},
            {"id":5,"event_seq":7,"worker_id":"own-worker","action":"renew","at":9.5,"detail":null}
        ])
    );
    assert_eq!(
        body["warnings"],
        json!(["field user_id is unknown and was ignored; known: event_seq"])
    );
    assert!(!body.to_string().contains("never-output") && !body.to_string().contains("foreign"));
    for (event, error) in [
        (json!(8), "workspace claim not found"),
        (json!(0), "event_seq must be a positive integer"),
        (json!(-1), "event_seq must be a positive integer"),
        (json!(null), "event_seq must be a positive integer"),
    ] {
        let reply = primary_request(&transport, good, &call(json!({"event_seq":event})), true);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.body["result"]["structuredContent"],
            json!({"ok":false,"error":error})
        );
    }
    for args in [
        json!({}),
        json!({"event_seq":true}),
        json!({"event_seq":1.25}),
    ] {
        let reply = primary_request(&transport, good, &call(args), true);
        assert_eq!(reply.status, 400);
        assert!(reply.body.get("result").is_none());
    }
    let disabled = primary_request(
        &transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
        &call(json!({"event_seq":7})),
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
        let reply = primary_request(&transport, &headers, &call(json!({"event_seq":7})), false);
        assert!(matches!(reply.status, 403 | 503));
        assert!(reply.body.get("result").is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE workspace_claim_log RENAME TO old_log;
        CREATE TABLE workspace_claim_log(id INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT COLLATE NOCASE NOT NULL,event_seq INTEGER NOT NULL,worker_id TEXT NOT NULL,action TEXT NOT NULL,at REAL NOT NULL,detail TEXT);").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({"event_seq":7})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}

#[test]
fn raw_secretary_job_detail_requires_actual_configured_service_owner_and_read() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let db = rusqlite::Connection::open(&path).unwrap();
    let sql = include_str!("../../tests/fixtures/secretary_store_read.sql")
        .replace("fictional-owner", "fictional-configured-owner")
        .replace("fictional-foreign", "fictional-other-owner");
    db.execute_batch(&sql).unwrap();
    drop(db);
    let good = format!("Authorization: {AUTH}\r\n");
    let list = "/v1/workspace/secretary/deep-jobs";
    for target in [
        list,
        "/v1/workspace/secretary/deep-jobs?owner=fictional-other-owner",
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 403);
        assert_eq!(reply.body, json!({"error":"read_capability_disabled"}));
    }
    let base = "/v1/workspace/secretary/deep-jobs/";
    let own = format!("{base}secretary-{}", "a".repeat(32));
    let foreign = format!("{base}secretary-{}", "d".repeat(32));
    let malformed = format!("{base}bad?owner=fictional-other-owner");
    for target in [&own, &foreign, &malformed] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 403);
        assert_eq!(reply.body, json!({"error":"read_capability_disabled"}));
    }
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE user_preferences SET value='1' WHERE user_id='fictional-configured-owner' AND key='capability:read'",[]).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let reference: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/secretary_store_read_reference.json"
    ))
    .unwrap();
    for (target, key) in [
        (list, "accepted:100"),
        (
            "/v1/workspace/secretary/deep-jobs?status=accepted&limit=1",
            "accepted:1",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?status=accepted&status=&limit=%2B01&owner=",
            "accepted:1",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?status=completed&limit=2_0",
            "completed:20",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?status=running",
            "running:20",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?status=failed",
            "failed:20",
        ),
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, json!({"jobs":reference[key]}));
    }
    for (target, error) in [
        (
            "/v1/workspace/secretary/deep-jobs?owner=fictional-other-owner",
            "invalid secretary job query",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?limit=1&limit=2",
            "invalid secretary job query",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?status=bad&limit=101",
            "unsupported secretary job status",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?status=bad&limit=oops",
            "invalid literal for int() with base 10: 'oops'",
        ),
        (
            "/v1/workspace/secretary/deep-jobs?limit=-1",
            "secretary job limit must be between 1 and 100",
        ),
    ] {
        let req = request(&transport, "GET", target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 400);
        assert_eq!(reply.body, json!({"error":error}));
    }
    let req = request(&transport, "POST", list, &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 403);
    let req = request(
        &transport,
        "GET",
        list,
        "Authorization: Bearer fictional-other\r\n",
    )
    .unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 503);
    for target in [
        own.clone(),
        format!("{own}?unused="),
        format!("{base}%73ecretary-{}", "a".repeat(32)),
    ] {
        let req = request(&transport, "GET", &target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, json!({"job":reference["get"]}));
    }
    let req = request(&transport, "GET", &foreign, &good).unwrap();
    let reply = transport.serve_received(req).unwrap();
    assert_eq!(reply.status, 404);
    assert_eq!(reply.body, json!({"error":"secretary job not found"}));
    for (target, error) in [
        (
            format!("{own}?owner=fictional-other-owner"),
            "invalid secretary job query",
        ),
        (
            format!("{base}%2573ecretary-{}", "a".repeat(32)),
            "invalid secretary job id",
        ),
        (
            format!("{base}secretary-{}", "A".repeat(32)),
            "invalid secretary job id",
        ),
    ] {
        let req = request(&transport, "GET", &target, &good).unwrap();
        let reply = transport.serve_received(req).unwrap();
        assert_eq!(reply.status, 400);
        assert_eq!(reply.body, json!({"error":error}));
    }
    for headers in ["", "Authorization: Bearer fictional-other\r\n"] {
        let req = request(&transport, "GET", &own, headers).unwrap();
        assert_eq!(transport.serve_received(req).unwrap().status, 503);
    }
    let req = request(&transport, "POST", &own, &good).unwrap();
    assert_eq!(transport.serve_received(req).unwrap().status, 403);
    let f2 = Fixture::new();
    let (other, _) = fixture(&f2);
    let req = request(&transport, "GET", &own, &good).unwrap();
    assert_eq!(other.serve_received(req).unwrap().status, 403);
    assert_eq!(fs::read(path).unwrap(), before);
}

#[test]
fn actual_primary_workspace_poll_owner_cursor_head_and_body_limit() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own chat',2,'telegram:10','p1','direct'),
        ('fictional-other-owner','excluded','excluded','route','telegram','Excluded chat',1,'telegram:10','p2','direct'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign chat',999,'telegram:10','p3','direct');
        INSERT INTO workspace_exclusions(user_id,conversation_id,source,reason,created_at,updated_at) VALUES
        ('fictional-other-owner','excluded','telegram','excluded',1,1);
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at) VALUES
        ('fictional-other-owner','telegram','one','same','sender','Own one',1),
        ('fictional-other-owner','telegram','three','same','sender','Own three',3),
        ('fictional-other-owner','telegram','hidden','excluded','sender','Hidden',5),
        ('fictional-configured-owner','telegram','one','same','foreign','Foreign',99);
        INSERT INTO workspace_events(seq,user_id,source,message_id,conversation_id,eligible) VALUES
        (1,'fictional-other-owner','telegram','one','same',1),
        (3,'fictional-other-owner','telegram','three','same',1),
        (5,'fictional-other-owner','telegram','hidden','excluded',1),
        (99,'fictional-configured-owner','telegram','one','same',1);").unwrap();
    db.execute(
        "UPDATE messages SET body=?1 WHERE user_id='fictional-other-owner' AND message_id='one'",
        ["я".repeat(4097)],
    )
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |arguments: serde_json::Value| {
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.workspace.poll","arguments":arguments}})
    };
    for (invalid, kind) in [
        (json!(true), "boolean"),
        (json!("fictional-private-message"), "string"),
        (json!({"fictional-private-message":true}), "object"),
    ] {
        let reply = primary_request(&transport, good, &call(json!({"limit":invalid})), true);
        assert_eq!(reply.status, 400);
        assert_eq!(
            reply.body["error"],
            format!("field limit: expected integer, got {kind}; example: {{\"limit\":1}}")
        );
        assert!(!reply.body.to_string().contains("fictional-private-message"));
    }
    let denied = primary_request(
        &transport,
        "Authorization: Bearer wrong\r\n",
        &call(json!({"limit":true})),
        false,
    );
    assert!(matches!(denied.status, 403 | 503));
    assert!(!denied.body.to_string().contains("field limit"));
    let reply = primary_request(
        &transport,
        good,
        &call(json!({"after":"0","limit":"1","user_id":"fictional-configured-owner"})),
        true,
    );
    assert_eq!(reply.status, 200);
    let body = &reply.body["result"]["structuredContent"];
    assert_eq!(body["schema"], "universal.workspace-events.v1");
    assert_eq!(body["cursor"], 1);
    assert_eq!(body["head"], 5);
    assert_eq!(body["events"].as_array().unwrap().len(), 1);
    assert_eq!(body["events"][0]["body"], "я".repeat(4096));
    assert_eq!(body["events"][0]["body_truncated"], true);
    assert_eq!(body["events"][0]["conversation_id"], "same");
    assert_eq!(
        body["warnings"],
        json!(["field user_id is unknown and was ignored; known: after, limit"])
    );
    let reply = primary_request(&transport, good, &call(json!({"after":1})), true);
    assert_eq!(reply.status, 200);
    let body = &reply.body["result"]["structuredContent"];
    assert_eq!(body["cursor"], 3);
    assert_eq!(body["head"], 5);
    assert_eq!(body["events"].as_array().unwrap().len(), 1);
    assert_eq!(body["events"][0]["body"], "Own three");
    assert!(body["events"][0].get("body_truncated").is_none());
    let reply = primary_request(&transport, good, &call(json!({"after":3})), true);
    assert_eq!(
        reply.body["result"]["structuredContent"],
        json!({"ok":true,"schema":"universal.workspace-events.v1","events":[],"cursor":3,"head":5})
    );
    for (args, error) in [
        (
            json!({"after":-1}),
            "workspace cursor must be a non-negative integer",
        ),
        (
            json!({"after":null}),
            "workspace cursor must be a non-negative integer",
        ),
        (
            json!({"limit":0}),
            "workspace limit must be between 1 and 100",
        ),
        (
            json!({"limit":101}),
            "workspace limit must be between 1 and 100",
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
    db.execute_batch("ALTER TABLE workspace_events RENAME TO old_workspace_events;
        CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT COLLATE NOCASE NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,eligible INTEGER NOT NULL DEFAULT 0,reconciled INTEGER NOT NULL DEFAULT 0,UNIQUE(user_id,source,message_id));").unwrap();
    drop(db);
    let changed = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call(json!({})), true);
    assert_eq!(reply.status, 503);
    assert!(reply.body.get("result").is_none());
    drop(transport);
    assert_eq!(fs::read(&path).unwrap(), changed);
}
