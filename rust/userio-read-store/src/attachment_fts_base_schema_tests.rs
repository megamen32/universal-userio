use super::*;

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(ATTACHMENT_TEXT).unwrap();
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
fn matches_text(db: &Connection, needle: &str) -> i64 {
    db.query_row(
        "SELECT count(*) FROM attachment_search_fts WHERE attachment_search_fts MATCH ?1",
        [needle],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn fresh_structure_and_two_triggers_only_then_idempotent() {
    let mut db = fixture();
    let mut tx = db.transaction().unwrap();
    stage_attachment_fts_base_schema(&mut tx).unwrap();
    validate_fts(&tx).unwrap();
    let triggers: i64 = tx
        .query_row(
            "SELECT count(*) FROM main.sqlite_schema WHERE type='trigger'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(triggers, 2);
    assert!(!exists(&tx, "attachment_text_replace").unwrap());
    assert!(!exists(&tx, "attachment_revision_messages_insert").unwrap());
    assert!(!exists(&tx, "search_index_state").unwrap());
    let before = schema(&tx);
    stage_attachment_fts_base_schema(&mut tx).unwrap();
    assert_eq!(schema(&tx), before);
    tx.rollback().unwrap();
    assert!(!exists(&db, "attachment_search_fts").unwrap());
}

#[test]
fn synthetic_insert_delete_triggers_exact_and_preexisting_text_not_backfilled() {
    let mut db = fixture();
    db.execute_batch(
        "INSERT INTO attachment_search_text VALUES('fictional-a','s','m',0,'existingbeacon')",
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    stage_attachment_fts_base_schema(&mut tx).unwrap();
    // External content is not populated automatically by this source phase.
    assert_eq!(matches_text(&tx, "existingbeacon"), 0);
    tx.execute_batch(
        "INSERT INTO attachment_search_text VALUES('fictional-b','s','m',0,'syntheticneedle')",
    )
    .unwrap();
    assert_eq!(matches_text(&tx, "syntheticneedle"), 1);
    stage_attachment_fts_base_schema(&mut tx).unwrap();
    assert_eq!(matches_text(&tx, "syntheticneedle"), 1);
    tx.execute_batch("DELETE FROM attachment_search_text WHERE user_id='fictional-b'")
        .unwrap();
    assert_eq!(matches_text(&tx, "syntheticneedle"), 0);
    let remaining: i64 = tx
        .query_row("SELECT count(*) FROM attachment_search_text", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(remaining, 1);
    tx.rollback().unwrap();
}

#[test]
fn partial_or_conflicting_structure_is_never_repaired() {
    for ddl in [
        FTS.to_owned(),
        INSERT_TRIGGER.to_owned(),
        "CREATE TABLE attachment_search_fts_content(value TEXT)".to_owned(),
        format!(
            "{}{}{}",
            FTS.replace("tokenize='trigram'", "tokenize='unicode61'"),
            INSERT_TRIGGER,
            DELETE_TRIGGER
        ),
    ] {
        let mut db = fixture();
        db.execute_batch(&ddl).unwrap();
        let mut tx = db.transaction().unwrap();
        let before = schema(&tx);
        assert!(stage_attachment_fts_base_schema(&mut tx).is_err());
        assert_eq!(schema(&tx), before);
        assert!(!tx.is_autocommit());
    }
}

#[test]
fn missing_or_malformed_relational_prerequisite_refused() {
    for ddl in [
        String::new(),
        ATTACHMENT_TEXT.replace(
            "PRIMARY KEY(user_id,source,message_id,idx)",
            "PRIMARY KEY(source,message_id,idx)",
        ),
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(&ddl).unwrap();
        let mut tx = db.transaction().unwrap();
        assert!(matches!(
            stage_attachment_fts_base_schema(&mut tx),
            Err(AttachmentFtsBaseError::Prerequisite(_))
        ));
        assert!(!exists(&tx, "attachment_search_fts").unwrap());
    }
}

#[test]
fn attached_schema_refused_before_any_structure() {
    let mut db = fixture();
    db.execute_batch("ATTACH DATABASE ':memory:' AS fictional_extra")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_attachment_fts_base_schema(&mut tx),
        Err(AttachmentFtsBaseError::Prerequisite(_))
    ));
    assert!(!exists(&tx, "attachment_search_fts").unwrap());
}
