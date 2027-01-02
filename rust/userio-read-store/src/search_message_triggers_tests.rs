use super::*;
use crate::{
    search_document_base_schema::create_search_document_base,
    search_text_udf::register_search_text_udf,
};

const TOY_MESSAGES: &str = "CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,
    message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,sender TEXT NOT NULL,
    body TEXT NOT NULL,deleted_at REAL,PRIMARY KEY(user_id,source,message_id))";

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}

fn fixture(db: &mut Connection) -> Transaction<'_> {
    register_search_text_udf(db).unwrap();
    let mut tx = db.transaction().unwrap();
    tx.execute_batch(TOY_MESSAGES).unwrap();
    create_search_document_base(&mut tx).unwrap();
    tx
}

fn document(db: &Connection, owner: &str) -> Option<(String, String)> {
    db.query_row(
        "SELECT conversation_id,text FROM search_documents WHERE user_id=?1",
        [owner],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .unwrap()
}

#[test]
fn fictional_two_owner_insert_edit_delete_and_deleted_state() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = fixture(&mut db);
    assert!(stage_search_message_triggers(&mut tx).unwrap());
    let v = version(&tx);
    assert!(!stage_search_message_triggers(&mut tx).unwrap());
    assert_eq!(version(&tx), v);
    tx.execute_batch(
        "INSERT INTO messages VALUES('toy-a','toy','same','chat-a','ЁЖ','alpha',NULL);
      INSERT INTO messages VALUES('toy-b','toy','same','chat-b','B','beta',NULL);
      INSERT INTO messages VALUES('toy-a','toy','hidden','chat-a','A','hidden',1);",
    )
    .unwrap();
    assert_eq!(
        document(&tx, "toy-a"),
        Some(("chat-a".into(), "alpha еж".into()))
    );
    assert_eq!(
        document(&tx, "toy-b"),
        Some(("chat-b".into(), "beta b".into()))
    );
    tx.execute_batch(
        "UPDATE messages SET body='gamma',conversation_id='moved'
        WHERE user_id='toy-a' AND message_id='same';",
    )
    .unwrap();
    assert_eq!(
        document(&tx, "toy-a"),
        Some(("moved".into(), "gamma еж".into()))
    );
    assert_eq!(
        document(&tx, "toy-b"),
        Some(("chat-b".into(), "beta b".into()))
    );
    tx.execute_batch("UPDATE messages SET deleted_at=2 WHERE user_id='toy-b';")
        .unwrap();
    assert_eq!(document(&tx, "toy-b"), None);
    tx.execute_batch(
        "UPDATE messages SET deleted_at=NULL WHERE user_id='toy-b';
        DELETE FROM messages WHERE user_id='toy-a';",
    )
    .unwrap();
    assert_eq!(document(&tx, "toy-a"), None);
    assert_eq!(
        document(&tx, "toy-b"),
        Some(("chat-b".into(), "beta b".into()))
    );
    let hit: String = tx
        .query_row(
            "SELECT text FROM search_fts WHERE search_fts MATCH 'beta'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(hit, "beta b");
    let misses: i64 = tx
        .query_row(
            "SELECT count(*) FROM search_fts WHERE search_fts MATCH 'gamma'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(misses, 0);
    tx.rollback().unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn partial_or_conflicting_trigger_block_is_not_repaired() {
    for ddl in [
        TRIGGERS[0].1,
        "CREATE TRIGGER search_message_insert AFTER INSERT ON messages BEGIN SELECT 1; END",
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        let mut tx = fixture(&mut db);
        tx.execute_batch(ddl).unwrap();
        let v = version(&tx);
        assert!(matches!(
            stage_search_message_triggers(&mut tx),
            Err(SearchMessageTriggersError::IncompatibleTriggers)
        ));
        assert_eq!(version(&tx), v);
        assert!(!trigger_exists(&tx, TRIGGERS[1].0, TRIGGERS[1].1).unwrap());
    }
}

#[test]
fn missing_scalar_or_document_prerequisite_is_not_created() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    tx.execute_batch(TOY_MESSAGES).unwrap();
    create_search_document_base(&mut tx).unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_search_message_triggers(&mut tx),
        Err(SearchMessageTriggersError::IncompatibleScalar)
    ));
    assert_eq!(version(&tx), v);
    tx.rollback().unwrap();
    register_search_text_udf(&db).unwrap();
    let mut tx = db.transaction().unwrap();
    tx.execute_batch(TOY_MESSAGES).unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_search_message_triggers(&mut tx),
        Err(SearchMessageTriggersError::DocumentBase(_))
    ));
    assert_eq!(version(&tx), v);
}

#[test]
fn incompatible_message_rowid_refused_before_any_trigger() {
    let mut db = Connection::open_in_memory().unwrap();
    register_search_text_udf(&db).unwrap();
    let mut tx = db.transaction().unwrap();
    tx.execute_batch(TOY_MESSAGES).unwrap();
    tx.execute_batch("ALTER TABLE messages ADD COLUMN rowid INTEGER")
        .unwrap();
    create_search_document_base(&mut tx).unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_search_message_triggers(&mut tx),
        Err(SearchMessageTriggersError::IncompatibleMessages)
    ));
    assert_eq!(version(&tx), v);
}
