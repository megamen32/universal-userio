use super::super::super::stage_search_relational_base_schema;
use super::super::stage_attachment_fts_base_schema;
use super::*;

const MESSAGES:&str="CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,body TEXT NOT NULL,deleted_at REAL,
    PRIMARY KEY(user_id,source,message_id));";
const ATTACHMENTS:&str="CREATE TABLE message_attachments(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,idx INTEGER NOT NULL,
    kind TEXT NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));";

fn fixture(messages: &str, attachments: &str) -> Connection {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(messages).unwrap();
    db.execute_batch(attachments).unwrap();
    let mut tx = db.transaction().unwrap();
    stage_search_relational_base_schema(&mut tx).unwrap();
    stage_attachment_fts_base_schema(&mut tx).unwrap();
    tx.commit().unwrap();
    db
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
fn revision(db: &Connection, owner: &str, message: &str, idx: i64) -> i64 {
    db.query_row("SELECT revision FROM attachment_search_revision WHERE user_id=?1 AND source='s' AND message_id=?2 AND idx=?3",
        (&owner,&message,idx),|r|r.get(0)).unwrap()
}
fn text_count(db: &Connection, owner: &str, message: &str, idx: i64) -> i64 {
    db.query_row("SELECT count(*) FROM attachment_search_text WHERE user_id=?1 AND source='s' AND message_id=?2 AND idx=?3",
        (&owner,&message,idx),|r|r.get(0)).unwrap()
}
fn seed(db: &Connection) {
    for owner in ["fictional-a", "fictional-b"] {
        db.execute(
            "INSERT INTO messages(user_id,source,message_id,body) VALUES(?1,'s','m','body')",
            [owner],
        )
        .unwrap();
        for idx in 0..3 {
            if idx < 2 {
                db.execute(
                    "INSERT INTO message_attachments VALUES(?1,'s','m',?2,'fixture')",
                    (owner, idx),
                )
                .unwrap();
            }
            db.execute(
                "INSERT INTO attachment_search_revision VALUES(?1,'s','m',?2,0)",
                (owner, idx),
            )
            .unwrap();
            db.execute(
                "INSERT INTO attachment_search_text VALUES(?1,'s','m',?2,'fictionaltext')",
                (owner, idx),
            )
            .unwrap();
        }
    }
}

#[test]
fn exact_block_idempotent_and_rollback_preserves_prior_structure() {
    let mut db = fixture(MESSAGES, ATTACHMENTS);
    let prior = schema(&db);
    let mut tx = db.transaction().unwrap();
    stage_attachment_cleanup_revision_structure(&mut tx).unwrap();
    assert_eq!(TRIGGERS.len(), 11);
    for &(name, ddl) in TRIGGERS {
        exact_sql(&tx, name, "trigger", ddl).unwrap();
    }
    let after = schema(&tx);
    stage_attachment_cleanup_revision_structure(&mut tx).unwrap();
    assert_eq!(schema(&tx), after);
    tx.rollback().unwrap();
    assert_eq!(schema(&db), prior);
}

#[test]
fn synthetic_attachment_changes_only_touch_same_owner_message_and_index() {
    let mut db = fixture(MESSAGES, ATTACHMENTS);
    seed(&db);
    let mut tx = db.transaction().unwrap();
    stage_attachment_cleanup_revision_structure(&mut tx).unwrap();
    tx.execute_batch(
        "UPDATE message_attachments SET kind='changed' WHERE user_id='fictional-a' AND idx=0;
        DELETE FROM message_attachments WHERE user_id='fictional-a' AND idx=1;
        INSERT INTO message_attachments VALUES('fictional-a','s','m',2,'fixture');",
    )
    .unwrap();
    for idx in 0..3 {
        assert_eq!(revision(&tx, "fictional-a", "m", idx), 1);
        assert_eq!(text_count(&tx, "fictional-a", "m", idx), 0);
        assert_eq!(revision(&tx, "fictional-b", "m", idx), 0);
        assert_eq!(text_count(&tx, "fictional-b", "m", idx), 1);
    }
    tx.rollback().unwrap();
}

#[test]
fn synthetic_message_revisions_and_deleted_at_cleanup_preserve_other_owner() {
    let mut db = fixture(MESSAGES, ATTACHMENTS);
    seed(&db);
    db.execute_batch("INSERT INTO attachment_search_revision VALUES('fictional-a','s','new',0,0)")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    stage_attachment_cleanup_revision_structure(&mut tx).unwrap();
    tx.execute_batch("INSERT INTO messages(user_id,source,message_id,body) VALUES('fictional-a','s','new','fixture');
        UPDATE messages SET body='changed' WHERE user_id='fictional-a' AND message_id='m';").unwrap();
    assert_eq!(revision(&tx, "fictional-a", "new", 0), 1);
    for idx in 0..3 {
        assert_eq!(revision(&tx, "fictional-a", "m", idx), 1);
        assert_eq!(text_count(&tx, "fictional-a", "m", idx), 1);
    }
    tx.execute_batch(
        "UPDATE messages SET deleted_at=5 WHERE user_id='fictional-a' AND message_id='m';
        DELETE FROM messages WHERE user_id='fictional-a' AND message_id='m';",
    )
    .unwrap();
    for idx in 0..3 {
        assert_eq!(revision(&tx, "fictional-a", "m", idx), 3);
        assert_eq!(text_count(&tx, "fictional-a", "m", idx), 0);
        assert_eq!(revision(&tx, "fictional-b", "m", idx), 0);
        assert_eq!(text_count(&tx, "fictional-b", "m", idx), 1);
    }
    tx.rollback().unwrap();
}

#[test]
fn partial_or_conflicting_trigger_set_is_never_repaired() {
    for ddl in [
        TRIGGERS[0].1.to_owned(),
        TRIGGERS[0].1.replace("idx=new.idx", "idx=999"),
    ] {
        let mut db = fixture(MESSAGES, ATTACHMENTS);
        db.execute_batch(&ddl).unwrap();
        let mut tx = db.transaction().unwrap();
        let before = schema(&tx);
        assert!(stage_attachment_cleanup_revision_structure(&mut tx).is_err());
        assert_eq!(schema(&tx), before);
        assert!(!tx.is_autocommit());
    }
}

#[test]
fn absent_deleted_at_or_bad_attachment_key_refuses_before_registration() {
    for (messages, attachments) in [
        (
            MESSAGES.replace(",deleted_at REAL", ""),
            ATTACHMENTS.to_owned(),
        ),
        (
            MESSAGES.to_owned(),
            ATTACHMENTS.replace(
                "PRIMARY KEY(user_id,source,message_id,idx)",
                "PRIMARY KEY(source,message_id,idx)",
            ),
        ),
    ] {
        let mut db = fixture(&messages, &attachments);
        let mut tx = db.transaction().unwrap();
        let before = schema(&tx);
        assert!(matches!(
            stage_attachment_cleanup_revision_structure(&mut tx),
            Err(AttachmentCleanupRevisionError::IncompatibleTarget(_))
        ));
        assert_eq!(schema(&tx), before);
    }
}

#[test]
fn absent_fts_prerequisite_refuses_before_registration() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(MESSAGES).unwrap();
    db.execute_batch(ATTACHMENTS).unwrap();
    let mut tx = db.transaction().unwrap();
    stage_search_relational_base_schema(&mut tx).unwrap();
    let before = schema(&tx);
    assert!(matches!(
        stage_attachment_cleanup_revision_structure(&mut tx),
        Err(AttachmentCleanupRevisionError::FtsPrerequisite(_))
    ));
    assert_eq!(schema(&tx), before);
}
