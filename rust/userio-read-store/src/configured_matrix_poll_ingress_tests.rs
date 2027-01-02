use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::configured_connected_poll_source::ConnectedPollCursor, ReadStore,
};
use rusqlite::{params, OpenFlags};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}
#[test]
fn actual_matrix_selected_projected_rows_commit_and_exact_selected_cursor_postread() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    use std::os::unix::fs::OpenOptionsExt;
    let path = std::env::temp_dir().join(format!(
        "fictional-matrix-ingress-{}-{}.sqlite",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    let fixture = Fixture(path);
    let mut writer = Connection::open(&fixture.0).unwrap();
    writer.execute_batch(r#"CREATE TABLE users(id TEXT,username TEXT,role TEXT);CREATE TABLE settings(key TEXT,value TEXT);
INSERT INTO users VALUES('fixture-owner','fixture-display','owner');INSERT INTO settings VALUES('service_owner_user_id','fixture-owner');
CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,conversation_key TEXT,sender TEXT,route_id TEXT,identity_id TEXT,response_mode TEXT,updated_at REAL,PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,sender_is_bot INTEGER,edited_at REAL,provider_read INTEGER,outbox_receipt TEXT,provider_reply_to TEXT,provider_thread_id TEXT,deleted_at REAL,seen_at REAL,PRIMARY KEY(user_id,source,message_id));
CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,through_message_rowid INTEGER);
CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER,queued_at REAL,UNIQUE(user_id,source,message_id));
CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,PRIMARY KEY(user_id,old_id));
CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,updated_at REAL,is_explicit INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(user_id,source,sender));
CREATE TABLE identities(user_id TEXT,source TEXT,external_id TEXT,identity_id TEXT,PRIMARY KEY(user_id,source,external_id));
CREATE TABLE reply_rules(user_id TEXT,identity_id TEXT,source TEXT,route_id TEXT,response_mode TEXT,PRIMARY KEY(user_id,identity_id,source));
CREATE TABLE contact_address_aliases(user_id TEXT,address TEXT,conversation_id TEXT,PRIMARY KEY(user_id,address)); "#).unwrap();
    let account = "matrix:0000000000000000000000000001";
    let own = "@owner:fixture.invalid";
    let reference = "connector:aaaaaaaaaaaaaaaaaaaaaaaa";
    writer
        .execute(
            "INSERT INTO provider_accounts VALUES('fixture-owner',?1,'matrix',?2,1,1,?3)",
            params![account, own, reference],
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO user_preferences VALUES('fixture-owner',?1,'prior',0)",
            params![format!("source_cursor:{account}")],
        )
        .unwrap();
    let reader = Connection::open_with_flags(&fixture.0, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let store = ReadStore { connection: reader };
    let owner = store
        .observe_configured_owner(
            configured_service_match(
                "Bearer fictional-matrix-ingress",
                "fictional-matrix-ingress",
            )
            .unwrap()
            .unwrap(),
        )
        .unwrap();
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let matrix = owner
        .observe_configured_matrix_poll_sources(&store)
        .unwrap();
    let mut cursor = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut cursor).unwrap();
    let selected = matrix
        .retain_selected_matrix_slot(batch.matrix_slot(0).unwrap().unwrap())
        .unwrap();
    let projected=project_connected_inbox(account,own,&["!one:fixture.invalid","!two:fixture.invalid"],&[
        json!({"room_id":"!one:fixture.invalid","event_id":"$one","sender":"@sender:fixture.invalid","body":"  body  ","received_at":3.0,"direction":"incoming"}),
        json!({"room_id":"!two:fixture.invalid","event_id":"$two","sender":own,"body":"out","received_at":4.0,"direction":"outgoing"}),
            json!({"room_id":"!one:fixture.invalid","event_id":"$one","sender":"@sender:fixture.invalid","body":" final edit ","received_at":5.0,"direction":"incoming"}),
    ],true,||None).unwrap();
    let rows = canonical_rows(&projected, account, false).unwrap();
    let account = SelectedIngressAccount::Matrix {
        account_ref: account,
        credential_ref: reference,
        own_user: own,
    };
    let guard = |_: &Connection| selected.recheck().map_err(|_| InboundWriteError::Scope);
    let next = "opaque:/+?=sync";
    let wrong = project_connected_inbox("matrix:0000000000000000000000000001",own,&["!one:fixture.invalid"],&[
        json!({"room_id":"!one:fixture.invalid","event_id":"$wrong","sender":"@sender:fixture.invalid","body":"original","received_at":3.0,"direction":"incoming"}),
        json!({"room_id":"!one:fixture.invalid","event_id":"$wrong","sender":"@foreign:fixture.invalid","body":"foreign replacement","received_at":4.0,"direction":"incoming"}),
    ],true,||None).unwrap();
    let wrong_rows = canonical_rows(&wrong, "matrix:0000000000000000000000000001", false).unwrap();
    let mut tx = writer.transaction().unwrap();
    assert!(stage_complete_text_page(
        &mut tx,
        &store,
        &owner,
        account,
        &wrong_rows,
        SelectedPageCursor::Matrix {
            prior: Some("prior"),
            candidate: Some(next)
        },
        guard
    )
    .is_err());
    let count: i64 = tx
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
    tx.rollback().unwrap();
    let mut tx = writer.transaction().unwrap();
    let staged = stage_complete_text_page(
        &mut tx,
        &store,
        &owner,
        account,
        &rows,
        SelectedPageCursor::Matrix {
            prior: Some("prior"),
            candidate: Some(next),
        },
        guard,
    )
    .unwrap();
    tx.rollback().unwrap();
    assert!(staged
        .verify_committed(&writer, &store, &owner, account, |_| selected
            .recheck_expected_cursor(Some(next))
            .map_err(|_| InboundWriteError::Scope))
        .is_err());
    let mut tx = writer.transaction().unwrap();
    let staged = stage_complete_text_page(
        &mut tx,
        &store,
        &owner,
        account,
        &rows,
        SelectedPageCursor::Matrix {
            prior: Some("prior"),
            candidate: Some(next),
        },
        guard,
    )
    .unwrap();
    tx.commit().unwrap();
    let durable = staged
        .verify_committed(&writer, &store, &owner, account, |_| {
            selected
                .recheck_expected_cursor(Some(next))
                .map_err(|_| InboundWriteError::Scope)
        })
        .unwrap();
    assert_eq!(durable.counts().0, 2);
    assert_eq!(durable.counts().1, 1);
    assert_eq!(durable.cursor_readback().1, Some(next));
    let bodies: Vec<String> = {
        let mut s = writer
            .prepare("SELECT body FROM messages ORDER BY message_id")
            .unwrap();
        s.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(bodies, vec!["final edit", "out"]);
    let edited: f64 = writer
        .query_row(
            "SELECT edited_at FROM messages WHERE message_id='!one:fixture.invalid:$one'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(edited > 0.0);
    let n: i64 = writer
        .query_row("SELECT COUNT(*) FROM workspace_events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
    let listener: i64 = writer
        .query_row(
            "SELECT COUNT(*) FROM post_ingress_listener_queue",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(listener, 1);
}
