use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
const OWNER: &str = "fictional-owner";
const ACCOUNT: &str = "sms:fixture-device";
const PEER: &str = "+15550000001";
const DRAFT: &str = "fixture-draft";
const BODY: &str = "reviewed";
const RECEIPT: &str = "12345678-1234-1234-1234-123456789abc";
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
fn fixture() -> (Fixture, Connection) {
    let path = std::env::temp_dir().join(format!(
        "userio-sms-send-{}-{}.sqlite",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .unwrap();
    let db = Connection::open(&path).unwrap();
    db.execute_batch(include_str!("../tests/fixtures/draft_approved_replay.sql"))
        .unwrap();
    db.execute_batch("ALTER TABLE drafts ADD COLUMN created_at REAL NOT NULL DEFAULT 1;
       ALTER TABLE drafts ADD COLUMN delivery_attempts INTEGER NOT NULL DEFAULT 0;
       ALTER TABLE drafts ADD COLUMN delivery_next_check_at REAL;
       ALTER TABLE drafts ADD COLUMN delivery_last_checked_at REAL;
       ALTER TABLE drafts ADD COLUMN delivery_reason TEXT NOT NULL DEFAULT '';
       ALTER TABLE drafts ADD COLUMN delivery_evidence_json TEXT NOT NULL DEFAULT '{}';
       UPDATE drafts SET status='proposed',delivery_state='',approved_at=NULL,outbox_receipt=NULL,delivery_attempt_generation=0 WHERE user_id='fictional-owner' AND id='fixture-draft';
       ALTER TABLE conversations ADD COLUMN sender TEXT NOT NULL DEFAULT '';
       UPDATE conversations SET source='sms',account_ref='sms:fixture-device',sender='+15550000001',peer_id='+15550000001' WHERE user_id='fictional-owner' AND id='fixture-chat';
       CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
       INSERT INTO user_preferences VALUES('fictional-owner','capability:send','1',1);
       CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
       INSERT INTO users VALUES('fictional-owner','fixture','owner');
       CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
       INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
       CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,enabled INTEGER,can_reply INTEGER,can_read INTEGER,credential_ref TEXT,PRIMARY KEY(user_id,id));
       INSERT INTO provider_accounts VALUES('fictional-owner','sms:fixture-device','sms',1,1,1,'sms-agent:fixture-device');
       CREATE TABLE channel_routes(user_id TEXT,source TEXT,route_id TEXT,PRIMARY KEY(user_id,source,route_id));
       INSERT INTO channel_routes VALUES('fictional-owner','sms','fixture-route');
       CREATE TABLE workspace_triage(user_id TEXT,event_seq INTEGER,draft_ids_json TEXT,selected_draft_id TEXT,send_state TEXT,PRIMARY KEY(user_id,event_seq));
       CREATE TABLE draft_context_snapshots(user_id TEXT,draft_id TEXT,PRIMARY KEY(user_id,draft_id));
       CREATE TABLE draft_reply_origins(user_id TEXT,draft_id TEXT,PRIMARY KEY(user_id,draft_id));
       CREATE TABLE draft_delivery_reconciliation_events(event_id INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,draft_id TEXT NOT NULL,  checked_at REAL NOT NULL,automatic INTEGER NOT NULL,previous_status TEXT NOT NULL,previous_delivery_state TEXT NOT NULL,new_status TEXT NOT NULL,  new_delivery_state TEXT NOT NULL,resolution TEXT NOT NULL,reason TEXT NOT NULL,evidence_json TEXT NOT NULL);
       CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));").unwrap();
    (Fixture(path), db)
}
fn args() -> Value {
    json!({"draft_id":DRAFT,"confirm":true,"expected_text":BODY,"expected_chat_id":"fixture-chat","expected_attachments":[]})
}
fn journal(db: &Connection) -> (String, String, i64, Option<String>, String) {
    journal_for(db,DRAFT)
}
fn journal_for(db: &Connection,draft:&str) -> (String, String, i64, Option<String>, String) {
    db.query_row("SELECT status,delivery_state,delivery_attempt_generation,outbox_receipt,delivery_evidence_json FROM drafts WHERE user_id=?1 AND id=?2",params![OWNER,draft],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap()
}
fn mock(path: PathBuf, journal_ok: bool) -> (String, std::thread::JoinHandle<Vec<String>>) {
    mock_reconciliation(path, journal_ok, false)
}
fn mock_reconciliation(
    path: PathBuf,
    journal_ok: bool,
    reconcile: bool,
) -> (String, std::thread::JoinHandle<Vec<String>>) {
    mock_for_draft(path,journal_ok,reconcile,DRAFT.to_owned())
}
fn mock_for_draft(path:PathBuf,journal_ok:bool,reconcile:bool, draft:String)->(String,std::thread::JoinHandle<Vec<String>>){
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let join = std::thread::spawn(move || {
        let mut methods = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(8);
        while methods.len() < (if reconcile { 4 } else { 2 }) && Instant::now() < deadline {
            let (mut stream, _) = match listener.accept() {
                Ok(v) => v,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(e) => panic!("{e}"),
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(&stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut len = 0;
            let mut authorization = false;
            let mut idempotency = false;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    len = v.trim().parse::<usize>().unwrap();
                }
                if lower.trim_end()==format!("idempotency-key: {draft}") {
                    idempotency = true;
                }
                if lower.starts_with("authorization: bearer synthetic-gateway") {
                    authorization = true;
                }
            }
            assert!(authorization && idempotency);
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            drop(reader);
            let db = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
            let observed = journal_for(&db,&draft);
            if methods.len() < 2 {
                assert_eq!(observed.0, "sending");
                assert_eq!(observed.1, "claimed");
                assert_eq!(observed.4, "{}");
            } else {
                assert_eq!(observed.0, "delivery_unknown");
                assert_eq!(observed.1, "unknown");
            }
            assert_eq!(observed.2, 1);
            let payload=if first.starts_with("POST /v1/messages "){
                methods.push("POST".to_string());
                assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(),json!({"to":PEER,"body":BODY,"device_id":"fixture-device"}));
                json!({"id":RECEIPT,"status":"accepted_by_android","device_id":"fixture-device"})
            }else{
                assert!(first.starts_with("GET /v1/original-send?"));
                assert!(first.contains(&format!("recipient_sha256={:x}",Sha256::digest(PEER.as_bytes()))));
                assert!(first.contains(&format!("body_sha256={:x}",Sha256::digest(BODY.as_bytes()))));
                methods.push("GET".to_string());
                json!({"id":RECEIPT,"device_id":"fixture-device","status":if journal_ok || (reconcile && methods.len()==4) {"sent"}else{"unknown"},"evidence":"android_sms_sent_callback"})
            }.to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",payload.len(),payload).unwrap();
        }
        methods
    });
    (base, join)
}
#[test]
fn actual_sms_reconciliation_only_get_and_carrier_unconfirmed() {
    let (fixture, mut writer) = fixture();
    let read = crate::ReadStore {
        connection: Connection::open_with_flags(
            &fixture.0,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap(),
    };
    let (base, join) = mock_reconciliation(fixture.0.clone(), false, true);
    let policy = crate::auth_startup_config::fictional_sms_auth_startup(
        "synthetic-service",
        &base,
        "synthetic-gateway",
        OWNER,
        ACCOUNT,
    )
    .unwrap();
    let raw = "Bearer synthetic-service";
    let outer = read
        .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
        .unwrap();
    let inner = read
        .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
        .unwrap();
    assert_eq!(
        apply_primary_configured_sms_send(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &args(),
            || 10.
        )
        .unwrap()["error"],
        "delivery_outcome_unknown"
    );
    let mut wrong = args();
    wrong["expected_text"] = json!("changed");
    assert!(apply_primary_configured_sms_reconcile(
        &mut writer,
        &policy,
        raw,
        &read,
        &outer,
        &inner,
        &wrong,
        || 11.
    )
    .is_err());
    let pending = apply_primary_configured_sms_reconcile(
        &mut writer,
        &policy,
        raw,
        &read,
        &outer,
        &inner,
        &args(),
        || 11.,
    )
    .unwrap();
    assert_eq!(pending["resolution"], "unknown");
    assert_eq!(pending["retry_allowed"], false);
    assert_eq!(journal(&writer).0, "delivery_unknown");
    let positive = apply_primary_configured_sms_reconcile(
        &mut writer,
        &policy,
        raw,
        &read,
        &outer,
        &inner,
        &args(),
        || 12.,
    )
    .unwrap();
    assert_eq!(positive["resolution"], "delivered");
    assert_eq!(positive["receipt"], RECEIPT);
    assert_eq!(positive["delivery_confirmed"], false);
    assert_eq!(journal(&writer).0, "approved");
    assert_eq!(journal(&writer).2, 1);
    assert_eq!(
        apply_primary_configured_sms_reconcile(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &args(),
            || 13.
        )
        .unwrap()["receipt"],
        RECEIPT
    );
    assert_eq!(join.join().unwrap(), vec!["POST", "GET", "GET", "GET"]);
}
#[test]
fn actual_selected_bridge_committed_claim_before_post_and_readback_once() {
    for journal_ok in [true, false] {
        let (fixture, mut writer) = fixture();
        let read_db =
            Connection::open_with_flags(&fixture.0, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        let read = crate::ReadStore {
            connection: read_db,
        };
        let (base, join) = mock(fixture.0.clone(), journal_ok);
        let policy = crate::auth_startup_config::fictional_sms_auth_startup(
            "synthetic-service",
            &base,
            "synthetic-gateway",
            OWNER,
            ACCOUNT,
        )
        .unwrap();
        let raw = "Bearer synthetic-service";
        let outer = read
            .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
            .unwrap();
        let inner = read
            .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
            .unwrap();
        let mut wrong = args();
        wrong["expected_text"] = json!("changed");
        assert!(apply_primary_configured_sms_send(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &wrong,
            || 10.
        )
        .is_err());
        assert_eq!(journal(&writer).0, "proposed");
        assert_eq!(journal(&writer).2, 0);
        let result = apply_primary_configured_sms_send(
            &mut writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &args(),
            || 10.,
        )
        .unwrap();
        assert_eq!(join.join().unwrap(), vec!["POST", "GET"]);
        let row = journal(&writer);
        if journal_ok {
            assert_eq!(result["ok"], true);
            assert_eq!(result["receipt"], RECEIPT);
            assert_eq!(result["replay"], false);
            assert_eq!(row.0, "approved");
            assert_eq!(row.1, "delivered");
            assert_eq!(row.3.as_deref(), Some(RECEIPT));
            let replay = apply_primary_configured_sms_send(
                &mut writer,
                &policy,
                raw,
                &read,
                &outer,
                &inner,
                &args(),
                || 11.,
            )
            .unwrap();
            assert_eq!(replay["receipt"], RECEIPT);
            assert_eq!(replay["replay"], true);
        } else {
            assert_eq!(result["ok"], false);
            assert_eq!(result["error"], "delivery_outcome_unknown");
            assert_eq!(row.0, "delivery_unknown");
            assert!(row.3.is_none());
            assert!(apply_primary_configured_sms_send(
                &mut writer,
                &policy,
                raw,
                &read,
                &outer,
                &inner,
                &args(),
                || 11.
            )
            .is_err());
        }
        assert_eq!(journal(&writer).2, 1);
    }
}
#[test]
fn wrong_snapshot_or_unselected_account_does_not_claim() {
    let (fixture, mut writer) = fixture();
    let read_db =
        Connection::open_with_flags(&fixture.0, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let read = crate::ReadStore {
        connection: read_db,
    };
    let policy = crate::auth_startup_config::fictional_sms_auth_startup(
        "synthetic-service",
        "http://127.0.0.1:1",
        "synthetic-gateway",
        OWNER,
        "other-account",
    )
    .unwrap();
    let raw = "Bearer synthetic-service";
    let outer = read
        .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
        .unwrap();
    let inner = read
        .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
        .unwrap();
    assert!(apply_primary_configured_sms_send(
        &mut writer,
        &policy,
        raw,
        &read,
        &outer,
        &inner,
        &args(),
        || 10.
    )
    .is_err());
    let mut wrong = args();
    wrong["expected_text"] = json!("changed");
    assert!(apply_primary_configured_sms_send(
        &mut writer,
        &policy,
        raw,
        &read,
        &outer,
        &inner,
        &wrong,
        || 10.
    )
    .is_err());
    assert_eq!(journal(&writer).0, "proposed");
    assert_eq!(journal(&writer).2, 0);
}

#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[test]
fn actual_direct_personal_immediate_send_committed_original_and_no_replay() {
    for confirmed in [true,false] {
        let (fixture,mut writer)=fixture();
        let request_id="fixture-direct-request";
        let draft=crate::draft_prepare_store::manual_draft_id(OWNER,request_id);
        writer.execute("UPDATE drafts SET id=?1 WHERE user_id=?2 AND id=?3",params![draft,OWNER,DRAFT]).unwrap();
        writer.execute_batch("CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);").unwrap();
        writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope)VALUES('full',?1,?2,'personal','access','full_access')",params![OWNER,crate::private_token_digest::credential_digest("synthetic-personal").as_slice()]).unwrap();
        let read_db=Connection::open_with_flags(&fixture.0,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        read_db.execute_batch("PRAGMA query_only=ON").unwrap();
        let read=ReadStore{connection:read_db};
        let (base,join)=mock_for_draft(fixture.0.clone(),confirmed,false,draft.clone());
        let policy=crate::auth_startup_config::fictional_sms_auth_startup("synthetic-service",&base,"synthetic-gateway",OWNER,ACCOUNT).unwrap();
        let target="/v1/conversations/fixture-chat/send";
        let payload=json!({"body":BODY,"request_id":request_id});
        let headers=[("Authorization","Bearer synthetic-personal"),("Host","127.0.0.1:8123")];
        let configured=[("Authorization","Bearer synthetic-service"),("Host","127.0.0.1:8123")];
        let denied=crate::primary_write_transaction::direct_immediate_send_with_clock(&read,&mut writer,&policy,target,&configured,||panic!("configured principal must not read body"),||10.);
        assert_eq!(denied.status,403);
        assert_eq!(journal_for(&writer,&draft).0,"proposed");
        let result=crate::primary_write_transaction::direct_immediate_send_with_clock(&read,&mut writer,&policy,target,&headers,||Ok(payload.to_string().into_bytes()),||10.);
        assert_eq!(join.join().unwrap(),vec!["POST","GET"]);
        if confirmed {
            assert_eq!(result.status,200);assert_eq!(result.body,json!({"id":draft,"status":"approved","receipt":RECEIPT}));
            let replay=crate::primary_write_transaction::direct_immediate_send_with_clock(&read,&mut writer,&policy,target,&headers,||Ok(payload.to_string().into_bytes()),||11.);
            assert_eq!(replay.status,200);assert_eq!(replay.body,result.body);
        }else{
            assert_eq!(result.status,409);assert_eq!(result.body["retry_allowed"],false);
            assert_eq!(journal_for(&writer,&draft).0,"delivery_unknown");
            let replay=crate::primary_write_transaction::direct_immediate_send_with_clock(&read,&mut writer,&policy,target,&headers,||Ok(payload.to_string().into_bytes()),||11.);
            assert_ne!(replay.status,200);
        }
        assert_eq!(journal_for(&writer,&draft).2,1);
    }
}

#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[test]
fn actual_browser_draft_approval_uses_existing_draft_original_only(){
    for confirmed in [true,false] {
        let (fixture,mut writer)=fixture();
        let db=Connection::open_with_flags(&fixture.0,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        db.execute_batch("PRAGMA query_only=ON").unwrap();
        let read=ReadStore{connection:db};
        let (base,join)=mock_for_draft(fixture.0.clone(),confirmed,false,DRAFT.to_owned());
        let policy=crate::auth_startup_config::fictional_sms_auth_startup("synthetic-service",&base,"synthetic-gateway",OWNER,ACCOUNT).unwrap();
        let target=format!("/v1/drafts/{DRAFT}/approve");
        let headers=[("Authorization","Bearer synthetic-service"),("Host","127.0.0.1:8123")];
        let refused=crate::primary_write_transaction::direct_immediate_send_with_clock(&read,&mut writer,&policy,&target,&headers,||Ok(br#"{"body":"unreviewed"}"#.to_vec()),||10.);
        assert_ne!(refused.status,202);
        assert_eq!(journal(&writer).0,"proposed");
        let result=crate::primary_write_transaction::direct_immediate_send_with_clock(&read,&mut writer,&policy,&target,&headers,||Ok(b"{}".to_vec()),||10.);
        assert_eq!(join.join().unwrap(),vec!["POST","GET"]);
        if confirmed {
            assert_eq!(result.status,202);
            assert_eq!(result.body,json!({"id":DRAFT,"status":"approved"}));
        }else{
            assert_eq!(result.status,409);
            assert_eq!(result.body["retry_allowed"],false);
        }
        let replay=crate::primary_write_transaction::direct_immediate_send_with_clock(&read,&mut writer,&policy,&target,&headers,||Ok(Vec::new()),||11.);
        assert_eq!(replay.status,if confirmed{202}else{409});
        assert_eq!(journal(&writer).2,1);
    }
}

#[cfg(all(unix,feature="raw-http-transport",target_os="linux",target_pointer_width="64",any(target_env="gnu",target_env="musl"),feature="audited-writer-sqlite"))]
#[test]
fn actual_browser_reconciliation_reads_original_only_and_retains_unknown(){
    let (fixture,mut writer)=fixture();
    let db=Connection::open_with_flags(&fixture.0,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    let read=ReadStore{connection:db};
    let (base,join)=mock_reconciliation(fixture.0.clone(),false,true);
    let policy=crate::auth_startup_config::fictional_sms_auth_startup("synthetic-service",&base,"synthetic-gateway",OWNER,ACCOUNT).unwrap();
    let approve=format!("/v1/drafts/{DRAFT}/approve");
    let headers=[("Authorization","Bearer synthetic-service"),("Host","127.0.0.1:8123")];
    let send=crate::primary_write_transaction::direct_immediate_send_with_clock(&read,&mut writer,&policy,&approve,&headers,||Ok(b"{}".to_vec()),||10.);
    assert_eq!(send.status,409);
    let target=format!("/v1/drafts/{DRAFT}/reconcile-delivery");
    let mut payload=args();payload.as_object_mut().unwrap().remove("draft_id");
    let mut wrong=payload.clone();wrong["expected_text"]=json!("changed");
    let bind=|writer:&mut Connection, value:&Value, now:f64|crate::primary_write_transaction::direct_immediate_send_with_clock(&read,writer,&policy,&target,&headers,||Ok(value.to_string().into_bytes()),||now);
    assert_eq!(bind(&mut writer,&wrong,11.).status,409);
    let unknown=bind(&mut writer,&payload,11.);
    assert_eq!(unknown.status,200);assert_eq!(unknown.body["resolution"],"unknown");
    assert_eq!(unknown.body["retry_allowed"],false);
    assert_eq!(journal(&writer).0,"delivery_unknown");
    let success=bind(&mut writer,&payload,12.);
    assert_eq!(success.status,200);assert_eq!(success.body["resolution"],"delivered");
    assert_eq!(success.body["receipt"],RECEIPT);assert_eq!(success.body["delivery_confirmed"],false);
    assert_eq!(journal(&writer).0,"approved");assert_eq!(journal(&writer).2,1);
    assert_eq!(bind(&mut writer,&payload,13.).body["receipt"],RECEIPT);
    assert_eq!(join.join().unwrap(),vec!["POST","GET","GET","GET"]);
}
