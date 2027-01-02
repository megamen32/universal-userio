use super::*;

#[test]
fn actual_direct_rest_inbox_first_raw_channel_exact_owner() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','same','own','route','telegram','Own alpha',2,'telegram:10','p1'),
        ('fictional-other-owner','max','own-max','route','max','Other own source',1,'max:10','p2'),
        ('fictional-configured-owner','same','foreign','route','telegram','Foreign same id',999,'telegram:10','p4');
        INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,provider_reply_to,provider_read,seen_at) VALUES
        ('fictional-other-owner','telegram','new','same','sender','Own new',30,'',0,40),
        ('fictional-other-owner','telegram','older','same','sender','Own older',20,'',NULL,NULL),
        ('fictional-other-owner','max','max','max','sender','Other source',10,'',NULL,NULL),
        ('fictional-other-owner','telegram','seen','same','sender','Read content',50,'',1,NULL),
        ('fictional-configured-owner','telegram','new','same','foreign','Foreign content',999,'',0,NULL);").unwrap();
    drop(db);
    let before=fs::read(&path).unwrap();
    let TransportRuntime::Read(runtime)=&transport.runtime else{panic!("fixture reader")};
    let (runtime,policy)=runtime.retained_pair();
    let headers=[("Authorization","Bearer fixture-primary-full"),("Host","127.0.0.1:8123")];
    let reply=runtime.serve_stage_raw_request(policy,"GET","/v1/inbox?channel=telegram&channel=max&limit=1",&headers);
    assert_eq!(reply.status,200);
    assert_eq!(reply.body["messages"].as_array().unwrap().len(),2);
    assert_eq!(reply.body["messages"][0]["body"],"Own new");
    assert!(reply.body.get("ok").is_none());
    let upper=runtime.serve_stage_raw_request(policy,"GET","/v1/inbox?channel=Telegram",&headers);
    assert_eq!(upper.status,200);
    assert_eq!(upper.body,json!({"messages":[]}));
    let disabled=runtime.serve_stage_raw_request(policy,"GET","/v1/inbox",&[("Authorization",AUTH),("Host","127.0.0.1:8123")]);
    assert_eq!(disabled.status,403);
    assert_eq!(fs::read(&path).unwrap(),before);
}

#[test]
fn actual_direct_rest_auto_reply_rules_personal_only_no_read_gate() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let mut db=rusqlite::Connection::open(&path).unwrap();
    let tx=db.transaction().unwrap();
    crate::auto_reply_schema::stage_auto_reply_schema(&tx).unwrap();
    tx.execute_batch("INSERT OR REPLACE INTO user_preferences VALUES('fictional-other-owner','capability:read','0',0),('fictional-configured-owner','capability:read','1',0);INSERT INTO auto_reply_rules VALUES('fictional-other-owner','own-b','chat','keyword','hello','','reply',1,0,2,1,1),('fictional-other-owner','own-a','chat','regex','x','','reply2',0,1,1,1,1),('fictional-configured-owner','foreign','chat','keyword','private','','foreign reply',1,0,1,1,1);").unwrap();
    tx.commit().unwrap();drop(db);
    let before=fs::read(&path).unwrap();
    let TransportRuntime::Read(runtime)=&transport.runtime else{panic!("fixture reader")};
    let (runtime,policy)=runtime.retained_pair();
    let headers=[("Authorization","Bearer fixture-primary-full"),("Host","127.0.0.1:8123")];
    let reply=runtime.serve_stage_raw_request(policy,"GET","/v1/auto-replies",&headers);
    assert_eq!(reply.status,200);
    assert_eq!(reply.body["rules"].as_array().unwrap().len(),2);
    assert_eq!(reply.body["rules"][0]["id"],"own-a");
    assert_eq!(reply.body["rules"][1]["id"],"own-b");
    assert_eq!(reply.body["capabilities"]["chatgpt_live"],false);
    assert!(!reply.body.to_string().contains("foreign reply"));
    let service=runtime.serve_stage_raw_request(policy,"GET","/v1/auto-replies",&[("Authorization",AUTH),("Host","127.0.0.1:8123")]);
    assert_eq!(service.status,403);
    assert_eq!(service.body,json!({"error":"personal_login_required"}));
    assert_eq!(fs::read(&path).unwrap(),before);
}

#[test]
fn actual_direct_rest_secretary_exact_role_owner_and_read_gate() {
    let f=Fixture::new();
    let (transport,path)=fixture(&f);
    add_primary_fixture(&path);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE IF NOT EXISTS phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
      CREATE TABLE IF NOT EXISTS workspace_events(seq INTEGER PRIMARY KEY,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER);
      UPDATE users SET role='owner' WHERE id='fictional-other-owner';
      INSERT OR REPLACE INTO user_preferences VALUES('fictional-other-owner','capability:read','1',0);
      INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id) VALUES
        ('fictional-other-owner','own-secretary','own-secretary','route','telegram','Own alpha',2,'telegram:10','p1'),
        ('fictional-configured-owner','private-secretary','foreign-secretary','route','telegram','Foreign',999,'telegram:10','p4');").unwrap();
    drop(db);
    let before=fs::read(&path).unwrap();
    let TransportRuntime::Read(runtime)=&transport.runtime else{panic!("fixture reader")};
    let (runtime,policy)=runtime.retained_pair();
    let headers=[("Authorization","Bearer fixture-primary-full"),("Host","127.0.0.1:8123")];
    let route="/v1/conversations/own-secretary/secretary";
    let reply=runtime.serve_stage_raw_request(policy,"GET",route,&headers);
    assert_eq!(reply.status,200);
    assert_eq!(reply.body["conversation"]["id"],"own-secretary");
    assert_eq!(reply.body["triage"],serde_json::Value::Null);
    assert_eq!(reply.body["deep"],serde_json::Value::Null);
    assert_eq!(reply.body["summary"],"");
    assert_eq!(reply.body["owner_messages_after_current"],json!([]));
    let missing=runtime.serve_stage_raw_request(policy,"GET","/v1/conversations/private-secretary/secretary",&headers);
    assert_eq!(missing.status,404);
    assert_eq!(fs::read(&path).unwrap(),before);
    let db=rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE IF NOT EXISTS conversation_summaries(user_id TEXT,conversation_id TEXT,summary TEXT,through_message_rowid INTEGER,through_message_id TEXT,summarized_message_count INTEGER,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
      CREATE TABLE IF NOT EXISTS workspace_triage(user_id TEXT,event_seq INTEGER,request_id TEXT,status TEXT,attempts INTEGER,send_state TEXT,result_json TEXT,draft_ids_json TEXT,last_error TEXT,selected_draft_id TEXT,send_receipt TEXT,feedback_label TEXT,feedback_actor TEXT,feedback_at REAL);
      CREATE TABLE IF NOT EXISTS conversation_secretary_jobs(user_id TEXT,job_id TEXT,conversation_id TEXT,event_seq INTEGER,triage_request_id TEXT,actor TEXT,source TEXT,account_ref TEXT,peer_id TEXT,message_id TEXT,attempt INTEGER,status TEXT,created_at REAL,updated_at REAL,parent_job_id TEXT,session_id TEXT,session_url TEXT,result_text TEXT,last_error TEXT,worker_id TEXT);
      CREATE TABLE IF NOT EXISTS drafts(user_id TEXT,id TEXT,body TEXT,status TEXT,outbox_receipt TEXT);
      INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at,direction) VALUES
        ('fictional-other-owner','telegram','secret-in','own-secretary','sender','Own inbound',30,'incoming'),
        ('fictional-other-owner','telegram','secret-out','own-secretary','owner','Own reply',40,'outgoing'),
        ('fictional-configured-owner','telegram','secret-out','private-secretary','foreign','Foreign reply',999,'outgoing');
      INSERT INTO workspace_events(seq,user_id,source,message_id,conversation_id,eligible,reconciled)
        VALUES(701,'fictional-other-owner','telegram','secret-in','own-secretary',1,0);
      INSERT INTO workspace_triage(user_id,event_seq,request_id,status,attempts,send_state,result_json,draft_ids_json)
        VALUES('fictional-other-owner',701,'request','completed',1,'none','{\"importance\":0.84}','[]');").unwrap();
    let populated=runtime.serve_stage_raw_request(policy,"GET",route,&headers);
    assert_eq!(populated.status,200);
    assert_eq!(populated.body["conversation"]["event_seq"],701);
    assert_eq!(populated.body["triage"]["triage"]["importance"],0.84);
    assert_eq!(populated.body["owner_messages_after_current"],json!([{"message_id":"secret-out","body":"Own reply","received_at":40.0,"direction":"outgoing"}]));
    assert!(!populated.body.to_string().contains("Foreign reply"));
    db.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='fictional-other-owner' AND key='capability:read'").unwrap();
    let denied=runtime.serve_stage_raw_request(policy,"GET",route,&headers);
    assert_eq!(denied.status,403);
    assert_eq!(denied.body,json!({"error":"read_capability_disabled"}));
    db.execute_batch("UPDATE users SET role='user' WHERE id='fictional-other-owner'").unwrap();
    let denied=runtime.serve_stage_raw_request(policy,"GET",route,&headers);
    assert_eq!(denied.status,403);
    assert_eq!(denied.body,json!({"error":"owner required"}));
}
