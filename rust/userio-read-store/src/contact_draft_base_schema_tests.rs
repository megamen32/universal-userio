use super::*;

const OLD_CONTACT: &str =
    "CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,updated_at REAL,
    PRIMARY KEY(user_id,source,sender))";
const OLD_DRAFT: &str = "CREATE TABLE drafts(user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_id TEXT NOT NULL,
    body TEXT NOT NULL,status TEXT NOT NULL,created_at REAL NOT NULL,approved_at REAL,outbox_receipt TEXT,
    PRIMARY KEY(user_id,id))";

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn fresh_defaults_and_idempotence() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    create_contact_draft_base(&mut tx).unwrap();
    let v = version(&tx);
    let c = columns(&tx, "contact_names").unwrap();
    assert!(c
        .iter()
        .any(|c| c.matches(("is_explicit", "INTEGER", 1, Some("1"), 0))));
    assert_eq!(columns(&tx, "drafts").unwrap().len(), 17);
    create_contact_draft_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert!(columns(&db, "contact_names").unwrap().is_empty());
}

#[test]
fn old_and_partially_upgraded_shapes_remain_untouched() {
    for partial in [false, true] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(OLD_CONTACT).unwrap();
        db.execute_batch(OLD_DRAFT).unwrap();
        db.execute_batch("INSERT INTO contact_names VALUES ('fixture-a','local','peer','fictional',1); INSERT INTO drafts VALUES ('fixture-a','draft','conversation','fictional','fixture',2,NULL,NULL)").unwrap();
        if partial {
            db.execute_batch("ALTER TABLE contact_names ADD COLUMN is_explicit INTEGER NOT NULL DEFAULT 0; ALTER TABLE drafts ADD COLUMN schedule_date INTEGER").unwrap();
        }
        let v = version(&db);
        let mut tx = db.transaction().unwrap();
        create_contact_draft_base(&mut tx).unwrap();
        assert_eq!(version(&tx), v);
        assert_eq!(
            columns(&tx, "contact_names").unwrap().len(),
            if partial { 6 } else { 5 }
        );
        assert_eq!(
            columns(&tx, "drafts").unwrap().len(),
            if partial { 9 } else { 8 }
        );
        assert_eq!(
            tx.query_row("SELECT name FROM contact_names", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "fictional"
        );
        assert_eq!(
            tx.query_row("SELECT body FROM drafts", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "fictional"
        );
    }
}

#[test]
fn malformed_second_table_rolls_back_first_create_only() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE drafts(user_id TEXT,id TEXT)")
        .unwrap();
    let v = version(&db);
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        create_contact_draft_base(&mut tx),
        Err(ContactDraftBaseError::Incompatible("drafts"))
    ));
    assert_eq!(version(&tx), v);
    assert!(columns(&tx, "contact_names").unwrap().is_empty());
    assert!(!tx.is_autocommit());
}

#[test]
fn incompatible_existing_contact_refuses_without_drafts_creation() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE contact_names(user_id TEXT PRIMARY KEY)")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        create_contact_draft_base(&mut tx),
        Err(ContactDraftBaseError::Incompatible("contact_names"))
    ));
    assert!(columns(&tx, "drafts").unwrap().is_empty());
}

fn index_exists(db: &Connection) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1)",
        [DRAFTS_INDEX],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn separate_index_stage_keeps_base_wrapper_and_outer_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    create_contact_draft_base(&mut tx).unwrap();
    assert!(!index_exists(&tx));
    stage_drafts_conversation_index(&mut tx).unwrap();
    validate_drafts_index(&tx).unwrap();
    let v = version(&tx);
    stage_drafts_conversation_index(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    tx.rollback().unwrap();
    assert!(!index_exists(&db));
    assert!(columns(&db, "drafts").unwrap().is_empty());
}

#[test]
fn existing_old_compatible_drafts_shape_is_not_altered() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(OLD_DRAFT).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    stage_drafts_conversation_index(&mut tx).unwrap();
    assert_eq!(version(&tx), v + 1);
    assert_eq!(columns(&tx, "drafts").unwrap().len(), 8);
}

#[test]
fn conflicting_index_wrong_table_key_or_uniqueness_refused() {
    for conflict in [
        "CREATE TABLE unrelated_fixture(value TEXT);CREATE INDEX drafts_conversation_idx ON unrelated_fixture(value)",
        "CREATE INDEX drafts_conversation_idx ON drafts(conversation_id,user_id,created_at)",
        "CREATE UNIQUE INDEX drafts_conversation_idx ON drafts(user_id,conversation_id,created_at)",
        "CREATE INDEX drafts_conversation_idx ON drafts(user_id,conversation_id,created_at DESC)",
        "CREATE INDEX drafts_conversation_idx ON drafts(user_id,conversation_id,created_at) WHERE created_at>0",
    ] {
        let mut db=Connection::open_in_memory().unwrap();
        db.execute_batch(OLD_DRAFT).unwrap();
        db.execute_batch(conflict).unwrap();
        let mut tx=db.transaction().unwrap();
        let v=version(&tx);
        assert!(matches!(stage_drafts_conversation_index(&mut tx),Err(ContactDraftBaseError::Incompatible(DRAFTS_INDEX))));
        assert_eq!(version(&tx),v);
        assert!(index_exists(&tx));
        assert!(!tx.is_autocommit());
    }
}

#[test]
fn missing_drafts_table_does_not_create_index_or_base() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_drafts_conversation_index(&mut tx),
        Err(ContactDraftBaseError::Incompatible("drafts"))
    ));
    assert_eq!(version(&tx), v);
    assert!(!index_exists(&tx));
}
