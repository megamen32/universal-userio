use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::configured_connected_poll_source::ConnectedPollCursor,
    gmail_connected_mime::project_observation,
    gmail_imap_wire::{GmailImapObservation, RawGmailMessage},
    ReadStore,
};
use rusqlite::{params, Connection, OpenFlags};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
struct Fixture {
    path: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
fn fixture() -> (Fixture, Connection, ReadStore, String) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "fictional-gmail-ingress-{}-{}.sqlite",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    let fixture = Fixture { path };
    let writer = Connection::open(&fixture.path).unwrap();
    writer.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT);CREATE TABLE settings(key TEXT,value TEXT);
       INSERT INTO users VALUES('fixture-owner','fixture-display','owner');INSERT INTO settings VALUES('service_owner_user_id','fixture-owner');
       CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT,PRIMARY KEY(user_id,id));
       CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
       CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,conversation_key TEXT,sender TEXT,route_id TEXT,identity_id TEXT,response_mode TEXT,updated_at REAL,PRIMARY KEY(user_id,id));
       CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,sender_is_bot INTEGER,edited_at REAL,provider_read INTEGER,outbox_receipt TEXT,provider_reply_to TEXT,provider_thread_id TEXT,deleted_at REAL,seen_at REAL,PRIMARY KEY(user_id,source,message_id));
       CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,through_message_rowid INTEGER);").unwrap();
    let account = super::fixture_row().account_id;
    writer.execute("INSERT INTO provider_accounts VALUES('fixture-owner',?1,'email','fixture@gmail.invalid',1,1,'connector:aaaaaaaabbbbbbbbcccccccc')",params![account]).unwrap();
    writer
        .execute(
            "INSERT INTO user_preferences VALUES('fixture-owner',?1,'42:20',0)",
            params![format!("source_cursor:{account}")],
        )
        .unwrap();
    writer.execute("INSERT INTO conversations VALUES('fixture-owner','fictional-conv',?1,?1,'','direct',?2,'sender@example.invalid','email-read-only','','manual',0)",params![account,format!("{account}:sender@example.invalid")]).unwrap();
    let reader =
        Connection::open_with_flags(&fixture.path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    (fixture, writer, ReadStore { connection: reader }, account)
}
fn selected_owner(
    store: &ReadStore,
) -> crate::configured_owner_principal::VerifiedConfiguredOwner<'_> {
    store
        .observe_configured_owner(
            configured_service_match("Bearer fictional-ingress", "fictional-ingress")
                .unwrap()
                .unwrap(),
        )
        .unwrap()
}
fn parsed(account: &str) -> ParsedGmailObservation {
    let raw=b"From: sender@example.invalid\r\nSubject: fixture\r\nDate: Tue, 02 Jan 2024 12:00:00 +0000\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nhello\r\n".to_vec();
    project_observation(
        account,
        GmailImapObservation {
            uid_validity: 42,
            initial: false,
            messages: vec![
                RawGmailMessage {
                    uid: 21,
                    rfc822: raw.clone(),
                },
                RawGmailMessage {
                    uid: 22,
                    rfc822: raw,
                },
            ],
            candidate_cursor: Some("42:22".into()),
        },
        1730000000.0,
    )
    .unwrap()
}
fn count(db: &Connection) -> i64 {
    db.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))
        .unwrap()
}
fn cursor(db: &Connection, account: &str) -> String {
    db.query_row(
        "SELECT value FROM user_preferences WHERE user_id='fixture-owner' AND key=?1",
        params![format!("source_cursor:{account}")],
        |row| row.get(0),
    )
    .unwrap()
}
#[test]
fn actual_selected_gmail_rows_stage_and_replay_but_never_advance_cursor() {
    let (_fixture, mut writer, store, account) = fixture();
    let owner = selected_owner(&store);
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let mut c = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut c).unwrap();
    let retained=crate::configured_owner_principal::configured_gmail_connected_source::retain_selected_gmail(&store,&owner,batch.email_slot(0).unwrap().unwrap()).unwrap();
    let parsed = parsed(&account);
    let mut tx = writer.transaction().unwrap();
    let receipt = retained
        .stage_parsed_rows(&mut tx, Some("42:20"), &parsed, &mut |_| Ok(()))
        .unwrap();
    assert_eq!(receipt.counts(), (2, 0, 0));
    assert_eq!(count(&tx), 2);
    assert_eq!(cursor(&tx, &account), "42:20");
    tx.commit().unwrap();
    assert_eq!(count(&writer), 2);
    assert_eq!(cursor(&writer, &account), "42:20");
    let row: (String, String, String, String) = writer
        .query_row(
            "SELECT source,conversation_id,sender,body FROM messages WHERE message_id=?1",
            params![format!("{account}:42:21")],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        row,
        (
            account.clone(),
            "fictional-conv".into(),
            "sender@example.invalid".into(),
            "Тема: fixture\n\nhello".into()
        )
    );
    let mut tx = writer.transaction().unwrap();
    let receipt = retained
        .stage_parsed_rows(&mut tx, Some("42:20"), &parsed, &mut |_| Ok(()))
        .unwrap();
    assert_eq!(receipt.counts(), (0, 2, 0));
    assert_eq!(cursor(&tx, &account), "42:20");
    tx.rollback().unwrap();
}
#[test]
fn selected_stage_refuses_foreign_key_stale_cursor_and_failed_postcheck_without_rows() {
    let (_fixture, mut writer, store, account) = fixture();
    let owner = selected_owner(&store);
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let mut c = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut c).unwrap();
    let retained=crate::configured_owner_principal::configured_gmail_connected_source::retain_selected_gmail(&store,&owner,batch.email_slot(0).unwrap().unwrap()).unwrap();
    let parsed = parsed(&account);
    let mut tx = writer.transaction().unwrap();
    tx.execute(
        "UPDATE user_preferences SET value='42:999' WHERE user_id='fixture-owner'",
        [],
    )
    .unwrap();
    assert!(retained
        .stage_parsed_rows(&mut tx, Some("42:20"), &parsed, &mut |_| Ok(()))
        .is_err());
    assert_eq!(count(&tx), 0);
    tx.rollback().unwrap();
    let mut tx = writer.transaction().unwrap();
    tx.execute(
        "UPDATE conversations SET conversation_key='foreign:key' WHERE user_id='fixture-owner'",
        [],
    )
    .unwrap();
    assert!(retained
        .stage_parsed_rows(&mut tx, Some("42:20"), &parsed, &mut |_| Ok(()))
        .is_err());
    assert_eq!(count(&tx), 0);
    tx.rollback().unwrap();
    let mut tx = writer.transaction().unwrap();
    let mut guard = |db: &Connection| {
        if count(db) > 0 {
            Err(crate::configured_owner_principal::configured_inbound_write::InboundWriteError::Readback)
        } else {
            Ok(())
        }
    };
    assert!(retained
        .stage_parsed_rows(&mut tx, Some("42:20"), &parsed, &mut guard)
        .is_err());
    assert_eq!(count(&tx), 0);
    assert_eq!(cursor(&tx, &account), "42:20");
    tx.commit().unwrap();
    assert_eq!(count(&writer), 0);
    assert_eq!(cursor(&writer, &account), "42:20");
}
