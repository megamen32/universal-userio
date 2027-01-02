use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
const OWNER: &str = "fictional-owner";
const ACCOUNT: &str = "whatsapp:fixture";
const PEER: &str = "123456@s.whatsapp.net";
const DRAFT: &str = "fixture-draft";
const BODY: &str = "reviewed";
const RECEIPT: &str = "fixtureMessage123";
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
fn fixture() -> (Fixture, Connection) {
    let path = std::env::temp_dir().join(format!(
        "userio-wa-send-{}-{}.sqlite",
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
       UPDATE conversations SET source='whatsapp',account_ref='whatsapp:fixture',peer_id='123456@s.whatsapp.net' WHERE user_id='fictional-owner' AND id='fixture-chat';
       CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
       INSERT INTO user_preferences VALUES('fictional-owner','capability:send','1',1);
       CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
       INSERT INTO users VALUES('fictional-owner','fixture','owner');
       CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
       INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
       CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,enabled INTEGER,can_reply INTEGER,credential_ref TEXT,PRIMARY KEY(user_id,id));
       INSERT INTO provider_accounts VALUES('fictional-owner','whatsapp:fixture','whatsapp',1,1,'whatsapp-qr:fixture');
       CREATE TABLE channel_routes(user_id TEXT,source TEXT,route_id TEXT,PRIMARY KEY(user_id,source,route_id));
       INSERT INTO channel_routes VALUES('fictional-owner','whatsapp','fixture-route');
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
fn journal_for(db: &Connection,draft:&str) -> (String,String,i64,Option<String>,String) {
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
        while methods.len() < if reconcile { 4 } else { 2 } && Instant::now() < deadline {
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
                if lower.starts_with("authorization: bearer synthetic-service") {
                    authorization = true;
                }
            }
            assert!(authorization);
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            drop(reader);
            let db = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
            let observed = journal_for(&db,&draft);
            if methods.len() < 2 {
                assert_eq!(observed.0, "sending");
                assert_eq!(observed.1, "claimed");
            } else {
                assert_eq!(observed.0, "delivery_unknown");
                assert_eq!(observed.1, "unknown");
            }
            assert_eq!(observed.2, 1);
            let pin: Value = serde_json::from_str(&observed.4).unwrap();
            assert_eq!(
                pin["whatsapp_connector_claim"]["attempt_id"],
                format!("{draft}:1")
            );
            assert_eq!(pin["whatsapp_connector_claim"]["account_ref"], ACCOUNT);
            let payload=if first.starts_with("POST /send "){
                methods.push("POST".to_string());
                assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(),json!({"chatId":PEER,"message":BODY,"user_id":OWNER,"account_ref":ACCOUNT,"attempt_id":format!("{draft}:1")}));
                json!({"ok":true,"chat_id":PEER,"messageId":RECEIPT,"messageIds":[RECEIPT]})
            }else{
                assert!(first.starts_with("GET /send-attempt?"));
                methods.push("GET".to_string());
                json!({"chat_id":PEER,"user_id":OWNER,"account_ref":ACCOUNT,"attempt_id":format!("{draft}:1"),"state":if journal_ok || (reconcile && methods.len()==4) {"sent"}else{"unknown"},"body_sha256":format!("{:x}",Sha256::digest(BODY.as_bytes())),"reply_id":"","message_id":RECEIPT})
            }.to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",payload.len(),payload).unwrap();
        }
        methods
    });
    (base, join)
}
#[test]
fn no_match_does_not_invalidate_active_original_send_fence() {
    use crate::primary_original_send_state::{exact_claim, persist_reconcile, ReconcileClaim};
    let (_fixture, mut writer) = fixture();
    let owner = AdmittedOwner::from_admission(OWNER).unwrap();
    let policy = crate::auth_startup_config::fictional_whatsapp_auth_startup(
        "synthetic-service",
        "http://127.0.0.1:12345",
        OWNER,
        ACCOUNT,
    )
    .unwrap();
    let bridge = policy.selected_whatsapp_bridge().unwrap();
    let args = args();
    let request = parse_approved_replay(&args).unwrap();
    let tx = writer.transaction().unwrap();
    let SendPlan::Claim(c) = claim_draft(&tx, &owner, &request, &bridge, 10.).unwrap() else {
        panic!("expected real original claim")
    };
    tx.commit().unwrap();
    let before = journal(&writer);
    let pending = ReconcileClaim {
        original: c,
        status: "sending".into(),
        state: "claimed".into(),
    };
    let tx = writer.transaction().unwrap();
    assert_eq!(
        persist_reconcile(
            &tx,
            &pending,
            None,
            11.,
            "provider_readback_no_exact_match",
            true
        )
        .unwrap()["resolution"],
        "unknown"
    );
    tx.commit().unwrap();
    assert_eq!(journal(&writer), before);
    assert!(exact_claim(&writer, &pending.original).unwrap());
    assert_eq!(writer.query_row("SELECT count(*) FROM draft_delivery_reconciliation_events WHERE user_id=?1 AND draft_id=?2 AND resolution='unknown'",params![OWNER,DRAFT],|r|r.get::<_,i64>(0)).unwrap(),1);
}

#[test]
fn actual_original_reconciliation_get_only_and_persisted_generation() {
    let (fixture, mut writer) = fixture();
    let read = crate::ReadStore {
        connection: Connection::open_with_flags(
            &fixture.0,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap(),
    };
    let (base, join) = mock_reconciliation(fixture.0.clone(), false, true);
    let policy = crate::auth_startup_config::fictional_whatsapp_auth_startup(
        "synthetic-service",
        &base,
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
    let first = apply_primary_configured_whatsapp_send(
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
    assert_eq!(first["error"], "delivery_outcome_unknown");
    let before = journal(&writer);
    assert_eq!(before.0, "delivery_unknown");
    let mut wrong = args();
    wrong["expected_text"] = json!("different reviewed body");
    assert!(apply_primary_configured_whatsapp_reconcile(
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
    let mut wrong = args();
    wrong["expected_chat_id"] = json!("foreign-chat");
    assert!(apply_primary_configured_whatsapp_reconcile(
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
    let pending = apply_primary_configured_whatsapp_reconcile(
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
    let positive = apply_primary_configured_whatsapp_reconcile(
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
    let after = journal(&writer);
    assert_eq!(
        (after.0, after.1, after.2, after.3),
        (
            String::from("approved"),
            String::from("delivered"),
            1,
            Some(RECEIPT.to_owned())
        )
    );
    assert_eq!(
        serde_json::from_str::<Value>(&after.4).unwrap()["whatsapp_connector_claim"],
        serde_json::from_str::<Value>(&before.4).unwrap()["whatsapp_connector_claim"]
    );
    assert_eq!(
        apply_primary_configured_whatsapp_reconcile(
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
        let policy = crate::auth_startup_config::fictional_whatsapp_auth_startup(
            "synthetic-service",
            &base,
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
        let result = apply_primary_configured_whatsapp_send(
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
            let replay = apply_primary_configured_whatsapp_send(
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
            assert!(apply_primary_configured_whatsapp_send(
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
    let policy = crate::auth_startup_config::fictional_whatsapp_auth_startup(
        "synthetic-service",
        "http://127.0.0.1:1",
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
    assert!(apply_primary_configured_whatsapp_send(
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
    assert!(apply_primary_configured_whatsapp_send(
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
fn actual_direct_personal_whatsapp_original_receipt_and_fenced_unknown(){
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
        let policy=crate::auth_startup_config::fictional_whatsapp_auth_startup("synthetic-service",&base,OWNER,ACCOUNT).unwrap();
        let target="/v1/conversations/fixture-chat/send";
        let payload=json!({"body":BODY,"request_id":request_id});
        let headers=[("Authorization","Bearer synthetic-personal"),("Host","127.0.0.1:8123")];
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
