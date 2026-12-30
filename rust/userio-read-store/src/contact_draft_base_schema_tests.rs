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
