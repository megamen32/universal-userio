use super::*;
fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(r#"CREATE TABLE users(id TEXT,username TEXT,role TEXT);CREATE TABLE settings(key TEXT,value TEXT);
INSERT INTO users VALUES('fixture-owner','fixture-display','owner');INSERT INTO settings VALUES('service_owner_user_id','fixture-owner');
CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,conversation_key TEXT,sender TEXT,route_id TEXT,identity_id TEXT,response_mode TEXT,updated_at REAL,PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,sender_is_bot INTEGER,edited_at REAL,provider_read INTEGER,outbox_receipt TEXT,provider_reply_to TEXT,provider_thread_id TEXT,deleted_at REAL,seen_at REAL,PRIMARY KEY(user_id,source,message_id));
CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,through_message_rowid INTEGER);
CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER,queued_at REAL,UNIQUE(user_id,source,message_id));
CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,reason TEXT,created_at REAL,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,source TEXT,reason TEXT,created_at REAL,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,PRIMARY KEY(user_id,old_id));
CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,updated_at REAL,is_explicit INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(user_id,source,sender));
CREATE TABLE identities(user_id TEXT,source TEXT,external_id TEXT,identity_id TEXT,PRIMARY KEY(user_id,source,external_id));
CREATE TABLE reply_rules(user_id TEXT,identity_id TEXT,source TEXT,route_id TEXT,response_mode TEXT,PRIMARY KEY(user_id,identity_id,source));
CREATE TABLE contact_address_aliases(user_id TEXT,address TEXT,conversation_id TEXT,PRIMARY KEY(user_id,address));CREATE TABLE search_profiles(user_id TEXT,conversation_id TEXT,username TEXT,first_name TEXT,last_name TEXT,phone TEXT,PRIMARY KEY(user_id,conversation_id));CREATE TABLE telegram_read_state(user_id TEXT,account_ref TEXT,peer_id TEXT,inbox_max INTEGER,PRIMARY KEY(user_id,account_ref,peer_id)); "#).unwrap();
    db.execute(
        "INSERT INTO telegram_read_state VALUES('fixture-owner','telegram:fixture','88',17)",
        [],
    )
    .unwrap();
    db
}
fn incoming(cursor: &str) -> PassiveTelegramIncoming {
    project_passive_incoming(&json!({"route_id":"telegram","account_id":"telegram:fixture","event":{"event_type":"new_message","cursor":cursor,"message":{"id":17,"peer_id":88,"message":"  original  ","date":"2024-01-02T03:04:05+00:00","outgoing":false,"sender_id":88,"reply_to_msg_id":5}}}),1730000000.0).unwrap()
}
#[test]
fn actual_passive_message_transaction_replay_and_newer_legacy_version_readback() {
    let mut db = fixture();
    let input = incoming("00123");
    let mut tx = db.transaction().unwrap();
    assert!(stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &input,
        1730000000.0,
        |_| Err(Error::Scope)
    )
    .is_err());
    let count: i64 = tx
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
    tx.rollback().unwrap();
    let mut tx = db.transaction().unwrap();
    let staged = stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &input,
        1730000000.0,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(staged.response()["accepted"], true);
    tx.commit().unwrap();
    staged.verify(&db).unwrap();
    let row: (String, Option<bool>, String) = db
        .query_row(
            "SELECT body,provider_read,provider_reply_to FROM messages",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, ("  original  ".into(), Some(true), "5".into()));
    let mut tx = db.transaction().unwrap();
    let replay = stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &input,
        1730000001.0,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(replay.response()["accepted"], false);
    tx.commit().unwrap();
    replay.verify(&db).unwrap();
    db.execute(
        "UPDATE messages SET message_id='88:17',body='newer edit',edited_at=?1",
        params![input.received_at + 10.0],
    )
    .unwrap();
    let input2 = incoming("00124");
    let mut tx = db.transaction().unwrap();
    let newer = stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &input2,
        1730000002.0,
        |_| Ok(()),
    )
    .unwrap();
    tx.commit().unwrap();
    newer.verify(&db).unwrap();
    assert_eq!(newer.response()["cursor"], "00124");
    assert_eq!(newer.response()["accepted"], false);
    assert_eq!(newer.stored_id, "88:17");
    assert_eq!(newer.message.body, "newer edit");
    let n: i64 = db
        .query_row("SELECT COUNT(*) FROM workspace_events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
}
