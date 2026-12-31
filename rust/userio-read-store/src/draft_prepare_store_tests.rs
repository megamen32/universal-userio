use super::*;
fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/draft_prepare_storage.sql"))
        .unwrap();
    db
}
fn primary_fixture() -> Connection {
    let db = fixture();
    db.execute_batch("ALTER TABLE conversations ADD COLUMN peer_id TEXT NOT NULL DEFAULT 'peer';
          UPDATE conversations SET source='telegram';
          INSERT INTO conversations VALUES('fictional-other','foreign-chat','fixture-account','telegram','other-peer');
          CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
          INSERT INTO phone_conversation_aliases VALUES('fictional-owner','alias','fixture-chat');
          CREATE TABLE provider_accounts(user_id TEXT NOT NULL,id TEXT NOT NULL,enabled INTEGER NOT NULL,can_reply INTEGER NOT NULL,PRIMARY KEY(user_id,id));
          INSERT INTO provider_accounts VALUES('fictional-owner','fixture-account',1,1),('fictional-other','fixture-account',1,1);
          CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
          INSERT INTO user_preferences VALUES('fictional-owner','capability:send','1',1);
          CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
          INSERT INTO users VALUES('fictional-owner','fixture','owner'),('fictional-other','other','user');
          CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
          INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
          CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
          CREATE TABLE draft_formatting(user_id TEXT,draft_id TEXT,entities TEXT,PRIMARY KEY(user_id,draft_id));
          CREATE TABLE vk_web_files(user_id TEXT,draft_id TEXT,upload_id TEXT);
          CREATE TABLE max_web_files(user_id TEXT,draft_id TEXT,upload_id TEXT);
          CREATE TABLE draft_reply_origins(user_id TEXT,draft_id TEXT,PRIMARY KEY(user_id,draft_id));
          CREATE TABLE draft_context_snapshots(user_id TEXT,draft_id TEXT,PRIMARY KEY(user_id,draft_id));
          CREATE TABLE workspace_triage(user_id TEXT,event_seq INTEGER,draft_ids_json TEXT,selected_draft_id TEXT,send_state TEXT,PRIMARY KEY(user_id,event_seq));").unwrap();
    for (id, bearer, scope) in [
        ("id-full", "synthetic-full", "full_access"),
        ("id-ro", "synthetic-ro", "read_only"),
    ] {
        db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,'fictional-owner',?2,'personal','access',?3,50)",
              params![id,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
    }
    db
}
fn count(db: &Connection) -> i64 {
    db.query_row("SELECT count(*) FROM drafts", [], |row| row.get(0))
        .unwrap()
}
#[test]
fn actual_known_chat_primary_prepare_retries_exact_owner_draft() {
    let read = primary_fixture();
    let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
        .unwrap()
        .unwrap();
    let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
        .unwrap()
        .unwrap();
    let ro = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
        .unwrap()
        .unwrap();
    let args = serde_json::json!({"conversation_id":"alias","text":"  fictional text \n","request_id":"fictional-request"});
    let mut writer = primary_fixture();
    assert!(apply_primary_stored_prepare_request(
        &mut writer,
        "synthetic-ro",
        &ro,
        &ro,
        &args,
        || 10.
    )
    .is_err());
    assert!(apply_primary_stored_prepare_request(&mut writer,"synthetic-full",&outer,&inner,&serde_json::json!({"conversation_id":"foreign-chat","text":"fictional text","request_id":"fictional-request"}),||10.).is_err());
    assert!(apply_primary_stored_prepare_request(&mut writer,"synthetic-full",&outer,&inner,&serde_json::json!({"conversation_id":"fixture-chat","account_ref":"foreign-account","text":"fictional text","request_id":"fictional-request"}),||10.).is_err());
    writer
        .execute_batch("UPDATE provider_accounts SET can_reply=0 WHERE user_id='fictional-owner'")
        .unwrap();
    assert!(apply_primary_stored_prepare_request(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 10.
    )
    .is_err());
    writer
        .execute_batch("UPDATE provider_accounts SET can_reply=1 WHERE user_id='fictional-owner'")
        .unwrap();
    let mut times = [10., 50.].into_iter();
    assert!(apply_primary_stored_prepare_request(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || times.next().unwrap()
    )
    .is_err());
    assert_eq!(count(&writer), 0);
    let first = apply_primary_stored_prepare_request(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 10.,
    )
    .unwrap();
    assert_eq!(first["conversation_id"], "fixture-chat");
    assert_eq!(first["body"], "fictional text");
    assert_eq!(first["approval_required"], true);
    assert_eq!(first["sent"], false);
    assert_eq!(first["expected_attachments"], serde_json::json!([]));
    assert_eq!(count(&writer), 1);
    let retry = apply_primary_stored_prepare_request(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 11.,
    )
    .unwrap();
    assert_eq!(retry, first);
    assert_eq!(count(&writer), 1);
    let created: f64 = writer
        .query_row("SELECT created_at FROM drafts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(created, 10.);
    let changed = serde_json::json!({"conversation_id":"alias","text":"changed","request_id":"fictional-request"});
    assert!(apply_primary_stored_prepare_request(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &changed,
        || 12.
    )
    .is_err());
    assert_eq!(count(&writer), 1);
}
#[test]
fn actual_configured_prepare_account_change_and_attachment_conflict_roll_back() {
    let read_db = primary_fixture();
    read_db.execute_batch("PRAGMA query_only=ON").unwrap();
    let read = crate::ReadStore {
        connection: read_db,
    };
    let policy =
        crate::auth_startup_config::fictional_auth_startup("synthetic-service", "").unwrap();
    let raw = "Bearer synthetic-service";
    let outer = read
        .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
        .unwrap();
    let inner = read
        .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
        .unwrap();
    let args = serde_json::json!({"conversation_id":"alias","text":"fictional text","request_id":"fictional-request"});
    let mut writer = primary_fixture();
    writer.execute_batch("CREATE TRIGGER revoke_account AFTER INSERT ON drafts BEGIN UPDATE provider_accounts SET enabled=0 WHERE user_id=NEW.user_id; END").unwrap();
    assert!(apply_primary_configured_prepare_request(
        &mut writer,
        &policy,
        raw,
        &read,
        &outer,
        &inner,
        &args,
        || 10.
    )
    .is_err());
    assert_eq!(count(&writer), 0);
    writer.execute_batch("DROP TRIGGER revoke_account").unwrap();
    let first = apply_primary_configured_prepare_request(
        &mut writer,
        &policy,
        raw,
        &read,
        &outer,
        &inner,
        &args,
        || 10.,
    )
    .unwrap();
    writer
        .execute(
            "INSERT INTO max_web_files VALUES('fictional-owner',?,'upload')",
            [first["draft_id"].as_str().unwrap()],
        )
        .unwrap();
    assert!(apply_primary_configured_prepare_request(
        &mut writer,
        &policy,
        raw,
        &read,
        &outer,
        &inner,
        &args,
        || 11.
    )
    .is_err());
    assert_eq!(count(&writer), 1);
}
#[test]
fn actual_primary_status_expires_same_owner_and_prepare_replays_only_after_expiry() {
    let read = primary_fixture();
    read.execute_batch("UPDATE api_tokens SET expires_at=NULL")
        .unwrap();
    let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
        .unwrap()
        .unwrap();
    let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
        .unwrap()
        .unwrap();
    let args =
        json!({"conversation_id":"alias","text":"fictional text","request_id":"fictional-request"});
    let status = json!({"conversation_id":"alias","request_id":"fictional-request"});
    let mut writer = primary_fixture();
    writer
        .execute_batch("UPDATE api_tokens SET expires_at=NULL")
        .unwrap();
    let first = apply_primary_stored_prepare_request(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 10.,
    )
    .unwrap();
    writer.execute_batch("INSERT INTO drafts VALUES('fictional-other','foreign-old','foreign-chat','foreign','proposed',10,NULL,'[]');
          INSERT INTO drafts VALUES('fictional-owner','leased','fixture-chat','leased','proposed',10,NULL,'[]');
          INSERT INTO workspace_triage VALUES('fictional-owner',1,'[\"leased\"]','leased','sending');").unwrap();
    let before = crate::primary_draft_status::apply_primary_stored_status_request(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &status,
        || 11.,
    )
    .unwrap();
    assert_eq!(
        before,
        json!({"ok":true,"draft":{"state":"present","id":first["draft_id"],"conversation_id":"fixture-chat","body":"fictional text","status":"proposed","receipt":null,"attachment_upload_ids":[]}})
    );
    let expired = crate::primary_draft_status::apply_primary_stored_status_request(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &status,
        || 259210.,
    )
    .unwrap();
    assert_eq!(expired, json!({"ok":true,"draft":{"state":"absent"}}));
    assert_eq!(count(&writer), 2);
    let replay = apply_primary_stored_prepare_request(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 259210.,
    )
    .unwrap();
    assert_eq!(replay, first);
    let at: f64 = writer
        .query_row(
            "SELECT created_at FROM drafts WHERE user_id='fictional-owner' AND id=?",
            [replay["draft_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(at, 259210.);
    let foreign_exists:bool=writer.query_row("SELECT EXISTS(SELECT 1 FROM drafts WHERE user_id='fictional-other' AND id='foreign-old')",[],|r|r.get(0)).unwrap();
    assert!(foreign_exists);
    let leased_exists: bool = writer
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM drafts WHERE user_id='fictional-owner' AND id='leased')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(leased_exists);
    // Direct prepare (without a status preceding it) also expires stale
    // existing rows before replaying the same request ID.
    let again = apply_primary_stored_prepare_request(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 518410.,
    )
    .unwrap();
    assert_eq!(again, first);
    let at: f64 = writer
        .query_row(
            "SELECT created_at FROM drafts WHERE id=?",
            [again["draft_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(at, 518410.);
}
#[test]
fn actual_configured_status_preserves_raw_receipt_uploads_and_foreign_chat_refusal() {
    let read_db = primary_fixture();
    read_db.execute_batch("PRAGMA query_only=ON").unwrap();
    let read = crate::ReadStore {
        connection: read_db,
    };
    let policy =
        crate::auth_startup_config::fictional_auth_startup("synthetic-service", "").unwrap();
    let raw = "Bearer synthetic-service";
    let outer = read
        .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
        .unwrap();
    let inner = read
        .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
        .unwrap();
    let mut writer = primary_fixture();
    writer.execute_batch("INSERT INTO conversations VALUES('fictional-owner','other-chat','fixture-account','telegram','other');
          INSERT INTO drafts VALUES('fictional-owner','stored','fixture-chat','body','approved',1,'opaque-receipt','[\"direct\"]');
          INSERT INTO vk_web_files VALUES('fictional-owner','stored','vk');
          INSERT INTO max_web_files VALUES('fictional-owner','stored','max');
          INSERT INTO drafts VALUES('fictional-other','missing','foreign-chat','foreign','approved',1,'foreign-receipt','[]');").unwrap();
    let request = |chat, id| json!({"conversation_id":chat,"draft_id":id});
    let run = |writer: &mut Connection, args: &Value| {
        crate::primary_draft_status::apply_primary_configured_status_request(
            writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            args,
            || 10.,
        )
        .unwrap()
    };
    assert_eq!(
        run(&mut writer, &request("alias", "stored")),
        json!({"ok":true,"draft":{"state":"present","id":"stored","conversation_id":"fixture-chat","body":"body","status":"approved","receipt":"opaque-receipt","attachment_upload_ids":["direct","vk","max"]}})
    );
    assert_eq!(
        run(&mut writer, &request("other-chat", "stored")),
        json!({"ok":false,"error":"draft_not_found"})
    );
    assert_eq!(
        run(&mut writer, &request("foreign-chat", "missing")),
        json!({"ok":false,"error":"conversation_not_found"})
    );
    assert_eq!(
        run(&mut writer, &request("alias", "missing")),
        json!({"ok":true,"draft":{"state":"absent"}})
    );
}
fn prepare(db: &mut Connection) -> Result<PreparedTextDraft, PrepareTextError> {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    prepare_text_draft(
        db,
        &owner,
        "fixture-draft",
        "fixture-chat",
        "fixture-account",
        "fixture",
        "fictional text",
        123.0,
    )
}

#[test]
fn exact_insert_retry_and_receipt_without_foreign_mutation() {
    let mut db = fixture();
    db.execute("INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at) VALUES ('foreign','fixture-draft','other','foreign body','approved',1)", []).unwrap();
    assert_eq!(
        prepare(&mut db).unwrap(),
        PreparedTextDraft {
            status: "proposed".into(),
            receipt: "".into(),
            created: true,
        }
    );
    assert!(!prepare(&mut db).unwrap().created);
    db.execute("UPDATE drafts SET status='approved',outbox_receipt='fixture-receipt' WHERE user_id='fictional-owner'", []).unwrap();
    assert_eq!(
        prepare(&mut db).unwrap(),
        PreparedTextDraft {
            status: "approved".into(),
            receipt: "fixture-receipt".into(),
            created: false,
        }
    );
    let (body, count): (String, i64) = (
        db.query_row("SELECT body FROM drafts WHERE user_id='foreign'", [], |r| {
            r.get(0)
        })
        .unwrap(),
        db.query_row("SELECT count(*) FROM drafts", [], |r| r.get(0))
            .unwrap(),
    );
    assert_eq!((body.as_str(), count), ("foreign body", 2));
}

#[test]
fn media_body_and_inflight_conflicts_preserve_record() {
    let mut db = fixture();
    prepare(&mut db).unwrap();
    db.execute("UPDATE drafts SET media_ids='[1]',body='changed'", [])
        .unwrap();
    assert!(matches!(
        prepare(&mut db),
        Err(PrepareTextError::MediaConflict)
    ));
    db.execute("UPDATE drafts SET media_ids='[]'", []).unwrap();
    assert!(matches!(
        prepare(&mut db),
        Err(PrepareTextError::RequestConflict)
    ));
    db.execute(
        "UPDATE drafts SET body='fictional text',status='sending'",
        [],
    )
    .unwrap();
    assert!(matches!(prepare(&mut db), Err(PrepareTextError::InFlight)));
    let status: String = db
        .query_row("SELECT status FROM drafts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(status, "sending");
    db.execute("UPDATE conversations SET account_ref='different'", [])
        .unwrap();
    assert!(matches!(
        prepare(&mut db),
        Err(PrepareTextError::BindingChanged)
    ));
}

#[test]
fn commit_failure_rolls_back() {
    let mut db = fixture();
    db.execute_batch("CREATE TABLE parent(id INTEGER PRIMARY KEY); CREATE TABLE deferred(child INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED); CREATE TRIGGER fail_commit AFTER INSERT ON drafts BEGIN INSERT INTO deferred VALUES (1); END;").unwrap();
    assert!(matches!(
        prepare(&mut db),
        Err(PrepareTextError::Storage(_))
    ));
    let count: i64 = db
        .query_row("SELECT count(*) FROM drafts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}
