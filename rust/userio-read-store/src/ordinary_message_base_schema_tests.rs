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

fn schema(db: &Connection) -> Vec<(String, String, Option<String>)> {
    let mut statement = db
        .prepare("SELECT name,type,sql FROM main.sqlite_schema ORDER BY name")
        .unwrap();
    let mapped = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    mapped.collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn per_object_stages_reassemble_exact_group_and_preserve_legacy_order() {
    let mut grouped = Connection::open_in_memory().unwrap();
    let gtx = grouped.transaction().unwrap();
    let expected = stage_ordinary_message_base(&gtx).unwrap();

    let mut staged = Connection::open_in_memory().unwrap();
    let tx = staged.transaction().unwrap();
    let a = stage_conversations_base(&tx).unwrap();
    assert_eq!(count(&tx, "table", "messages"), 0);
    assert_eq!(count(&tx, "table", "message_attachments"), 0);
    // Stand-ins for intervening legacy stages are deliberately independent
    // of this helper; no schema or effects for them are supplied here.
    let b = stage_messages_base(&tx).unwrap();
    assert_eq!(count(&tx, "index", "messages_conversation_idx"), 0);
    assert_eq!(count(&tx, "table", "message_attachments"), 0);
    let c = stage_message_base_indexes(&tx).unwrap();
    assert_eq!(count(&tx, "index", "messages_conversation_idx"), 1);
    assert_eq!(count(&tx, "table", "message_attachments"), 0);
    let d = stage_message_attachments_base(&tx).unwrap();
    assert_eq!(schema(&tx), schema(&gtx));
    assert_eq!(
        a.tables_created + b.tables_created + c.tables_created + d.tables_created,
        expected.tables_created
    );
    assert_eq!(
        a.indexes_created + b.indexes_created + c.indexes_created + d.indexes_created,
        expected.indexes_created
    );
    for outcome in [
        stage_conversations_base(&tx).unwrap(),
        stage_messages_base(&tx).unwrap(),
        stage_message_base_indexes(&tx).unwrap(),
        stage_message_attachments_base(&tx).unwrap(),
    ] {
        assert_eq!(
            outcome,
            OrdinaryMessageBaseOutcome {
                tables_created: 0,
                indexes_created: 0
            }
        );
    }
    tx.rollback().unwrap();
    assert_eq!(count(&staged, "table", "conversations"), 0);
    assert_eq!(count(&staged, "index", "messages_source_freshness_idx"), 0);
}

#[test]
fn per_object_stages_preserve_compatible_old_shapes() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE messages (
        user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
        conversation_id TEXT NOT NULL,sender TEXT NOT NULL,body TEXT NOT NULL,
        received_at REAL NOT NULL,seen_at REAL,PRIMARY KEY(user_id,source,message_id));
        CREATE TABLE message_attachments (
        user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
        idx INTEGER NOT NULL,kind TEXT NOT NULL,content_type TEXT NOT NULL,
        filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,
        PRIMARY KEY(user_id,source,message_id,idx));",
    )
    .unwrap();
    let before = schema(&db);
    let tx = db.transaction().unwrap();
    assert_eq!(stage_messages_base(&tx).unwrap().tables_created, 0);
    assert_eq!(
        stage_message_attachments_base(&tx).unwrap().tables_created,
        0
    );
    assert_eq!(schema(&tx), before);
    assert_eq!(stage_message_base_indexes(&tx).unwrap().indexes_created, 2);
    tx.rollback().unwrap();
    assert_eq!(schema(&db), before);
}

#[test]
fn split_indexes_require_message_table_and_preflight_both_before_creation() {
    let mut db = Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    assert!(matches!(
        stage_message_base_indexes(&tx),
        Err(OrdinaryMessageBaseError::IncompatibleObject("messages"))
    ));
    stage_messages_base(&tx).unwrap();
    tx.execute_batch("CREATE INDEX messages_source_freshness_idx ON messages(user_id,source,received_at,conversation_id)").unwrap();
    assert!(matches!(
        stage_message_base_indexes(&tx),
        Err(OrdinaryMessageBaseError::IncompatibleObject(
            "messages_source_freshness_idx"
        ))
    ));
    assert_eq!(count(&tx, "index", "messages_conversation_idx"), 0);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert_eq!(count(&db, "table", "messages"), 0);
}

#[test]
fn split_conflicting_later_object_does_not_commit_earlier_stage() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE VIEW message_attachments AS SELECT 1")
        .unwrap();
    let tx = db.transaction().unwrap();
    stage_conversations_base(&tx).unwrap();
    stage_messages_base(&tx).unwrap();
    assert!(matches!(
        stage_message_attachments_base(&tx),
        Err(OrdinaryMessageBaseError::IncompatibleObject(
            "message_attachments"
        ))
    ));
    assert_eq!(count(&tx, "table", "messages"), 1);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert_eq!(count(&db, "table", "messages"), 0);
    assert_eq!(count(&db, "view", "message_attachments"), 1);
}
