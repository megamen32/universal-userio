use super::*;
use rusqlite::Connection;

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,enabled INTEGER,can_read INTEGER,credential_ref TEXT,PRIMARY KEY(user_id,id));INSERT INTO provider_accounts VALUES('owner','max:10','max',1,1,'connector:fixture');CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,conversation_key TEXT,PRIMARY KEY(user_id,id));INSERT INTO conversations VALUES('owner','c','max','max:10','20','direct','max:max:10:20'),('foreign','c','max','max:10','20','direct','max:max:10:20');CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,sender_is_bot INTEGER,edited_at REAL,provider_read INTEGER,outbox_receipt TEXT,provider_reply_to TEXT,provider_thread_id TEXT,deleted_at REAL,seen_at REAL,PRIMARY KEY(user_id,source,message_id));CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,PRIMARY KEY(user_id,old_id));CREATE TABLE contact_address_aliases(user_id TEXT,address TEXT,conversation_id TEXT,PRIMARY KEY(user_id,address));CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,through_message_rowid INTEGER);").unwrap();
    db
}
fn row<'a>(id: &'a str, peer: &'a str, body: &'a str) -> InboundMessageRow<'a> {
    InboundMessageRow {
        message_id: id,
        peer_id: peer,
        sender: "sender",
        body,
        direction: "incoming",
        received_at: 1.0,
        sender_is_bot: false,
        edited_at: None,
        provider_read: None,
        provider_reply_to: "",
        provider_thread_id: "",
        reconciliation: true,
        attachments_present: false,
    }
}
fn account() -> SelectedIngressAccount<'static> {
    SelectedIngressAccount::Max {
        account_ref: "max:10",
        credential_ref: "connector:fixture",
        peer_id: "20",
    }
}

#[test]
fn actual_bound_message_insert_duplicate_and_scope_refusal() {
    let mut db = fixture();
    let tx = db.transaction().unwrap();
    let rows = [row("max:10|20:30", "20", "fictional")];
    let receipt = stage_bound_rows(&tx, "owner", account(), &rows).unwrap();
    assert_eq!(receipt.inserted, 1);
    let receipt = stage_bound_rows(&tx, "owner", account(), &rows).unwrap();
    assert_eq!(receipt.inserted, 0);
    assert_eq!(receipt.existing, 1);
    assert!(stage_bound_rows(
        &tx,
        "owner",
        account(),
        &[row("max:10|21:31", "21", "foreign")]
    )
    .is_err());
    assert!(stage_bound_rows(
        &tx,
        "owner",
        account(),
        &[row("max:10|20:30", "20", "changed")]
    )
    .is_err());
    assert_eq!(
        tx.query_row("SELECT body FROM messages WHERE user_id='owner'", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "fictional"
    );
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn modern_gmail_uses_legacy_sender_key_and_empty_peer_not_legacy_provider() {
    let mut db = fixture();
    db.execute_batch("INSERT INTO provider_accounts VALUES('owner','email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa','email',1,1,'connector:fixture');INSERT INTO conversations VALUES('owner','mail-c','email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa','email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa','','direct','email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa:alice@example.test');").unwrap();
    let tx = db.transaction().unwrap();
    let account = SelectedIngressAccount::Gmail {
        account_ref: "email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        credential_ref: "connector:fixture",
    };
    let mut message = row(
        "email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa:1:2",
        "Alice@example.test",
        "fictional",
    );
    message.sender = "Alice@example.test";
    assert_eq!(
        stage_bound_rows(&tx, "owner", account, &[message])
            .unwrap()
            .inserted,
        1
    );
    tx.execute(
        "UPDATE provider_accounts SET provider='gmail' WHERE id=?1",
        ["email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
    )
    .unwrap();
    assert!(stage_bound_rows(&tx, "owner", account, &[]).is_err());
    tx.rollback().unwrap();
}

#[test]
fn max_native_key_preserves_zero_peer_and_unsigned_message_id() {
    let account = SelectedIngressAccount::Max {
        account_ref: "max:10",
        credential_ref: "connector:fixture",
        peer_id: "0",
    };
    assert!(account.valid_key("0", "max:10|0:18446744073709551615"));
    assert!(!account.valid_key("0", "max:10|0:0"));
    assert!(!account.valid_key("0", "max:10|0:client-cid"));
    assert!(!account.valid_key("1", "max:10|1:2"));
}
