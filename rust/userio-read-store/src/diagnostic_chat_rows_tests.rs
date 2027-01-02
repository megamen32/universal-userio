use super::*;
use rusqlite::Connection;

fn seed() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    let schema: Value =
        serde_json::from_str(include_str!("../tests/fixtures/core_read_schema.json")).unwrap();
    for table in schema.as_array().unwrap() {
        db.execute_batch(table["ddl"].as_str().unwrap()).unwrap();
    }
    db.execute_batch(include_str!("../tests/fixtures/diagnostic_chat_read.sql"))
        .unwrap();
    db
}

#[test]
fn actual_rows_match_legacy_virtual_tail_and_scope() {
    let db = seed();
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    let before = db.total_changes();
    let tx = db.unchecked_transaction().unwrap();
    let selected = read_virtual_chat(&tx, "fictional-other-owner", "fixture-virtual")
        .unwrap()
        .unwrap();
    assert_eq!(selected.title, "Virtual fixture title");
    assert_eq!(selected.actor_ref, "opaque-fixture-actor");
    assert!(selected.truncated);
    assert_eq!(selected.messages.len(), 200);
    assert_eq!(
        selected.messages[0],
        json!({
            "user_id":"fictional-other-owner","source":"diagnostic","message_id":"fixture-message-997",
            "conversation_id":"fixture-virtual","sender":"fixture-sender","body":"Fixture virtual body 2",
            "direction":"incoming","received_at":1.0,"seen_at":null,"sender_is_bot":0,"edited_at":null,
            "provider_reply_to":"","provider_thread_id":"","provider_read":null,"deleted_at":null,"outbox_receipt":""
        })
    );
    assert_eq!(selected.messages[199]["body"], "Fixture virtual body 201");
    assert!(selected
        .messages
        .iter()
        .all(|m| m["user_id"] == "fictional-other-owner"));
    assert!(
        read_virtual_chat(&tx, "fictional-other-owner", "fixture-foreign-only")
            .unwrap()
            .is_none()
    );
    assert!(
        read_virtual_chat(&tx, "fictional-other-owner", "fixture-ordinary")
            .unwrap()
            .is_none()
    );
    assert!(read_virtual_chat(&tx, "fictional-other-owner", "")
        .unwrap()
        .is_none());
    tx.commit().unwrap();
    assert_eq!(db.total_changes(), before);
}

#[test]
fn corrupt_marker_and_nonvirtual_rows_never_expose_ordinary_content() {
    let db = seed();
    db.execute_batch("INSERT INTO diagnostic_chats VALUES ('fictional-other-owner','fixture-ordinary',
        'fixture-corrupt-id','fixture-corrupt-actor','mislabeled ordinary','fixture-corrupt-hash');").unwrap();
    let before = db.total_changes();
    let tx = db.unchecked_transaction().unwrap();
    assert!(
        read_virtual_chat(&tx, "fictional-other-owner", "fixture-ordinary")
            .unwrap()
            .is_none()
    );
    tx.commit().unwrap();
    assert_eq!(db.total_changes(), before);
    db.execute_batch("INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at)
      VALUES('fictional-other-owner','telegram','fixture-mixed','fixture-virtual','fixture-other','ordinary content',1000);").unwrap();
    let tx = db.unchecked_transaction().unwrap();
    assert!(read_virtual_chat(&tx, "fictional-other-owner", "fixture-virtual").is_err());
    tx.commit().unwrap();
    db.execute_batch(
        "DELETE FROM messages WHERE message_id='fixture-mixed';
        UPDATE messages SET outbox_receipt='fixture-nonvirtual-receipt'
          WHERE user_id='fictional-other-owner' AND message_id='fixture-message-798';",
    )
    .unwrap();
    let tx = db.unchecked_transaction().unwrap();
    assert!(read_virtual_chat(&tx, "fictional-other-owner", "fixture-virtual").is_err());
}

#[test]
fn missing_table_is_empty_but_unknown_schema_is_not() {
    let db = seed();
    db.execute_batch("DROP TABLE diagnostic_chats").unwrap();
    let tx = db.unchecked_transaction().unwrap();
    assert!(
        read_virtual_chat(&tx, "fictional-other-owner", "fixture-virtual")
            .unwrap()
            .is_none()
    );
    tx.commit().unwrap();
    db.execute_batch("CREATE VIEW diagnostic_chats AS SELECT 1 AS marker")
        .unwrap();
    let tx = db.unchecked_transaction().unwrap();
    assert!(read_virtual_chat(&tx, "fictional-other-owner", "fixture-virtual").is_err());
    tx.commit().unwrap();
    let db = seed();
    db.execute_batch("ALTER TABLE messages ADD COLUMN unknown_extra TEXT")
        .unwrap();
    let tx = db.unchecked_transaction().unwrap();
    assert!(read_virtual_chat(&tx, "fictional-other-owner", "fixture-virtual").is_err());
}
