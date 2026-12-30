use super::*;

fn count(db: &Connection, kind: &str, name: &str) -> i64 {
    db.query_row(
        "SELECT count(*) FROM main.sqlite_schema WHERE type=?1 AND name=?2",
        [kind, name],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn fresh_fixed_schema_is_idempotent_and_rollbackable() {
    let mut db = Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        stage_ordinary_message_base(&tx).unwrap(),
        OrdinaryMessageBaseOutcome {
            tables_created: 3,
            indexes_created: 2
        }
    );
    assert_eq!(
        stage_ordinary_message_base(&tx).unwrap(),
        OrdinaryMessageBaseOutcome {
            tables_created: 0,
            indexes_created: 0
        }
    );
    assert_eq!(count(&tx, "table", "conversations"), 1);
    let direction: String = tx
        .query_row(
            "SELECT dflt_value FROM pragma_table_info('messages')
        WHERE name='direction'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(direction, "'incoming'");
    tx.rollback().unwrap();
    assert_eq!(count(&db, "table", "conversations"), 0);
    assert_eq!(count(&db, "index", "messages_source_freshness_idx"), 0);
}

#[test]
fn compatible_older_tables_are_not_rebuilt_or_extended() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE messages (
        user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
        conversation_id TEXT NOT NULL,sender TEXT NOT NULL,body TEXT NOT NULL,
        received_at REAL NOT NULL,seen_at REAL,
        PRIMARY KEY(user_id,source,message_id));
        CREATE TABLE message_attachments (
        user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
        idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,
        filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
        PRIMARY KEY(user_id,source,message_id,idx));",
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        stage_ordinary_message_base(&tx).unwrap(),
        OrdinaryMessageBaseOutcome {
            tables_created: 1,
            indexes_created: 2
        }
    );
    for (table, col) in [
        ("messages", "direction"),
        ("message_attachments", "transcript"),
    ] {
        let n: i64 = tx
            .query_row(
                "SELECT count(*) FROM pragma_table_xinfo(?1,'main')
            WHERE name=?2",
                [table, col],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
    }
    tx.rollback().unwrap();
    assert_eq!(count(&db, "table", "messages"), 1);
    assert_eq!(count(&db, "table", "conversations"), 0);
}

#[test]
fn conflicting_objects_are_rejected_before_creation() {
    for ddl in [
        "CREATE TABLE messages(user_id TEXT NOT NULL PRIMARY KEY)",
        "CREATE VIEW message_attachments AS SELECT 1",
        "CREATE TABLE messages_source_freshness_idx(dummy INTEGER)",
        "CREATE TABLE Conversations(dummy INTEGER)",
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(ddl).unwrap();
        let tx = db.transaction().unwrap();
        assert!(matches!(
            stage_ordinary_message_base(&tx),
            Err(OrdinaryMessageBaseError::IncompatibleObject(_))
        ));
        assert_eq!(count(&tx, "table", "conversations"), 0);
        tx.rollback().unwrap();
    }
}

#[test]
fn wrong_message_index_direction_is_rejected_without_other_creation() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(TABLES[1].ddl).unwrap();
    db.execute_batch(
        "CREATE INDEX messages_source_freshness_idx ON
        messages(user_id,source,received_at,conversation_id)",
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    assert!(matches!(
        stage_ordinary_message_base(&tx),
        Err(OrdinaryMessageBaseError::IncompatibleObject(
            "messages_source_freshness_idx"
        ))
    ));
    assert_eq!(count(&tx, "table", "conversations"), 0);
}
