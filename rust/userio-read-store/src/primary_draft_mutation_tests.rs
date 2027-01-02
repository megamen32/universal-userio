use super::*;
fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/draft_prepare_storage.sql"))
        .unwrap();
    db.execute_batch("CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
      INSERT INTO user_preferences VALUES('fictional-owner','capability:send','1',1),('other','capability:send','1',1);
      CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
      INSERT INTO users VALUES('fictional-owner','fixture','owner'),('other','other','user');
      CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
      INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
      CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
      CREATE TABLE workspace_triage(user_id TEXT,event_seq INTEGER,draft_ids_json TEXT,selected_draft_id TEXT,send_state TEXT,PRIMARY KEY(user_id,event_seq));
      CREATE TABLE draft_context_snapshots(user_id TEXT,draft_id TEXT,PRIMARY KEY(user_id,draft_id));
      CREATE TABLE draft_reply_origins(user_id TEXT,draft_id TEXT,PRIMARY KEY(user_id,draft_id));
      INSERT INTO drafts VALUES
        ('fictional-owner','edit','fixture-chat','old','proposed',10,NULL,'[\"upload\"]'),
        ('fictional-owner','stale','fixture-chat','old stale','proposed',-300000,NULL,'[]'),
        ('fictional-owner','approved','fixture-chat','approved','approved',10,'receipt','[]'),
        ('fictional-owner','sending','fixture-chat','sending','sending',10,NULL,'[]'),
        ('fictional-owner','unknown','fixture-chat','unknown','delivery_unknown',10,NULL,'[]'),
        ('fictional-owner','rejected','fixture-chat','rejected','rejected',10,NULL,'[]'),
        ('other','edit','foreign-chat','foreign','proposed',10,NULL,'[]'),
        ('other','stale','foreign-chat','foreign stale','proposed',-300000,NULL,'[]'),
        ('other','foreign-only','foreign-chat','foreign only','proposed',10,NULL,'[]');").unwrap();
    for (id, bearer, owner, scope) in [
        ("full", "synthetic-full", "fictional-owner", "full_access"),
        ("ro", "synthetic-ro", "fictional-owner", "read_only"),
        ("other", "synthetic-other", "other", "full_access"),
    ] {
        db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,?2,?3,'personal','access',?4,50)",
            params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
    }
    db
}
fn row(db: &Connection, owner: &str, id: &str) -> Option<(String, String, Option<String>, String)> {
    db.query_row(
        "SELECT body,status,outbox_receipt,media_ids FROM drafts WHERE user_id=?1 AND id=?2",
        params![owner, id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .optional()
    .unwrap()
}
#[test]
fn actual_primary_edit_exact_owner_expiry_and_readback() {
    let read = fixture();
    let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
        .unwrap()
        .unwrap();
    let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
        .unwrap()
        .unwrap();
    let ro = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
        .unwrap()
        .unwrap();
    let args = json!({"draft_id":"edit","body":"  revised \n"});
    let mut writer = fixture();
    assert!(apply_primary_stored_draft_update(
        &mut writer,
        "synthetic-ro",
        &ro,
        &ro,
        &args,
        || 10.
    )
    .is_err());
    assert!(apply_primary_stored_draft_update(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &json!({"draft_id":"foreign-only","body":"changed"}),
        || 10.
    )
    .is_err());
    for id in ["approved", "sending", "unknown", "rejected"] {
        assert!(apply_primary_stored_draft_update(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &json!({"draft_id":id,"body":"changed"}),
            || 10.
        )
        .is_err());
    }
    writer
        .execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='fictional-owner'")
        .unwrap();
    assert!(apply_primary_stored_draft_update(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 10.
    )
    .is_err());
    writer
        .execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='fictional-owner'")
        .unwrap();
    let reply = apply_primary_stored_draft_update(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 10.,
    )
    .unwrap();
    assert_eq!(
        reply,
        json!({"ok":true,"draft":{"id":"edit","conversation_id":"fixture-chat","body":"revised","status":"proposed","sent":false}})
    );
    assert_eq!(
        row(&writer, "fictional-owner", "edit"),
        Some((
            "revised".into(),
            "proposed".into(),
            None,
            "[\"upload\"]".into()
        ))
    );
    assert!(row(&writer, "fictional-owner", "stale").is_none());
    assert_eq!(row(&writer, "other", "edit").unwrap().0, "foreign");
    assert!(row(&writer, "other", "stale").is_some());
}
#[test]
fn actual_configured_update_rollback_and_delete_protected() {
    let read_db = fixture();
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
    let mut writer = fixture();
    writer.execute_batch("CREATE TRIGGER sabotage_edit AFTER UPDATE OF body ON drafts WHEN NEW.user_id='fictional-owner' AND NEW.id='edit' BEGIN UPDATE drafts SET body='sabotaged' WHERE user_id=NEW.user_id AND id=NEW.id; END").unwrap();
    assert!(apply_primary_configured_draft_update(
        &mut writer,
        &policy,
        raw,
        &read,
        &outer,
        &inner,
        &json!({"draft_id":"edit","body":"revised"}),
        || 10.
    )
    .is_err());
    assert_eq!(row(&writer, "fictional-owner", "edit").unwrap().0, "old");
    writer.execute_batch("DROP TRIGGER sabotage_edit").unwrap();
    let del = |writer: &mut Connection, id: &str| {
        apply_primary_configured_draft_delete(
            writer,
            &policy,
            raw,
            &read,
            &outer,
            &inner,
            &json!({"draft_id":id}),
            || 10.,
        )
    };
    for id in ["approved", "sending", "unknown"] {
        assert!(del(&mut writer, id).is_err());
        assert!(row(&writer, "fictional-owner", id).is_some());
    }
    assert_eq!(
        del(&mut writer, "foreign-only").unwrap(),
        json!({"ok":true,"deleted":false})
    );
    assert!(row(&writer, "other", "foreign-only").is_some());
    assert_eq!(
        del(&mut writer, "rejected").unwrap(),
        json!({"ok":true,"deleted":true})
    );
    assert!(row(&writer, "fictional-owner", "rejected").is_none());
    assert!(
        row(&writer, "fictional-owner", "stale").is_some(),
        "delete does not run expiry"
    );
    writer.execute_batch("CREATE TRIGGER sabotage_delete AFTER DELETE ON drafts WHEN OLD.user_id='fictional-owner' AND OLD.id='edit' BEGIN INSERT INTO drafts VALUES(OLD.user_id,OLD.id,OLD.conversation_id,OLD.body,OLD.status,OLD.created_at,OLD.outbox_receipt,OLD.media_ids); END").unwrap();
    assert!(del(&mut writer, "edit").is_err());
    assert!(row(&writer, "fictional-owner", "edit").is_some());
}
