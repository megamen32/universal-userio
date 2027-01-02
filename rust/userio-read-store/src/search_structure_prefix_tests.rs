use super::*;
use rusqlite::Connection;

fn fixture() -> Connection {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    crate::ordinary_message_base_schema::stage_ordinary_message_base(&tx).unwrap();
    crate::conversation_schema_migration::migrate_conversation_account_ref_schema(&mut tx).unwrap();
    crate::conversation_schema_migration::migrate_conversation_schema(&mut tx).unwrap();
    crate::contact_draft_base_schema::create_contact_draft_base(&mut tx).unwrap();
    tx.commit().unwrap();
    crate::message_read_schema_migration::migrate_existing_message_read_schema(&mut db).unwrap();
    db
}

fn schema(db: &Connection) -> Vec<(String, String, Option<String>)> {
    let mut s = db
        .prepare("SELECT name,type,sql FROM main.sqlite_schema ORDER BY name")
        .unwrap();
    let rows = s
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
}

fn scalar_exists(db: &Connection) -> bool {
    db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_function_list WHERE name='userio_search_text' COLLATE NOCASE)", [], |r| r.get(0)).unwrap()
}

#[test]
fn fresh_structure_explicitly_incomplete_and_all_rolled_back() {
    let mut db = fixture();
    let before = schema(&db);
    assert!(!scalar_exists(&db));
    let tx = db.transaction().unwrap();
    assert_eq!(
        observe_search_structure_prefix(tx).unwrap(),
        SearchStructureBlocked::BaseAndBackfillMarkerProofMissing
    );
    assert_eq!(schema(&db), before);
    assert!(!scalar_exists(&db));
}

#[test]
fn late_attachment_conflict_rolls_back_earlier_structure() {
    let mut db = fixture();
    db.execute_batch("CREATE TABLE attachment_search_revision(unexpected TEXT)")
        .unwrap();
    let before = schema(&db);
    let tx = db.transaction().unwrap();
    assert!(matches!(
        observe_search_structure_prefix(tx),
        Err(SearchStructureError::Relational(_))
    ));
    assert_eq!(schema(&db), before);
    assert!(!scalar_exists(&db));
}

#[test]
fn prior_scalar_and_document_are_not_replaced() {
    let mut db = fixture();
    register_search_text_udf(&db).unwrap();
    let tx = db.transaction().unwrap();
    assert!(matches!(
        observe_search_structure_prefix(tx),
        Err(SearchStructureError::ExistingScalarUnproved)
    ));
    assert!(scalar_exists(&db));
    db.remove_function("userio_search_text", 1).unwrap();
    db.execute_batch("CREATE TABLE search_documents(unexpected TEXT)")
        .unwrap();
    let before = schema(&db);
    let tx = db.transaction().unwrap();
    assert!(matches!(
        observe_search_structure_prefix(tx),
        Err(SearchStructureError::ExistingStructureUnproved)
    ));
    assert_eq!(schema(&db), before);
    assert!(!scalar_exists(&db));
}

#[test]
fn actual_lexical_initialization_marks_fresh_zero_and_rolls_back() {
    let mut db = fixture();
    let before = schema(&db);
    let mut tx = db.transaction().unwrap();
    stage_lexical_initialization(&mut tx).unwrap();
    assert_eq!(
        tx.query_row(
            "SELECT value FROM search_index_state WHERE key='text_backfill_complete'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "0"
    );
    assert!(!scalar_exists(&tx));
    tx.rollback().unwrap();
    assert_eq!(schema(&db), before);
}

#[test]
fn actual_existing_catalogue_preserves_marker_and_rejects_tamper() {
    let mut db = fixture();
    let mut tx = db.transaction().unwrap();
    stage_lexical_initialization(&mut tx).unwrap();
    tx.execute("UPDATE search_index_state SET value='1'", [])
        .unwrap();
    let before = schema(&tx);
    stage_lexical_initialization(&mut tx).unwrap();
    assert_eq!(schema(&tx), before);
    assert_eq!(
        tx.query_row("SELECT value FROM search_index_state", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "1"
    );
    tx.execute("DELETE FROM search_index_state", []).unwrap();
    stage_lexical_initialization(&mut tx).unwrap();
    assert_eq!(
        tx.query_row("SELECT value FROM search_index_state", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "0"
    );
    tx.execute("UPDATE search_index_state SET value='invalid'", [])
        .unwrap();
    assert!(matches!(
        stage_lexical_initialization(&mut tx),
        Err(SearchStructureError::InvalidMarker)
    ));
    assert_eq!(
        tx.query_row("SELECT value FROM search_index_state", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "invalid"
    );
    tx.execute("UPDATE search_index_state SET value='1'", [])
        .unwrap();
    tx.execute_batch("DROP TRIGGER search_doc_insert").unwrap();
    assert!(matches!(
        stage_lexical_initialization(&mut tx),
        Err(SearchStructureError::ExistingCatalogue(_))
    ));
    assert!(!scalar_exists(&tx));
    tx.rollback().unwrap();
}

#[test]
fn actual_existing_lexical_repairs_missing_attachment_triggers_and_keeps_rows() {
    let mut db = fixture();
    let mut tx = db.transaction().unwrap();
    stage_lexical_initialization(&mut tx).unwrap();
    tx.execute("UPDATE search_index_state SET value='1'", [])
        .unwrap();
    tx.execute(
        "INSERT INTO attachment_search_text VALUES('a','fixture','m',0,'existing text')",
        [],
    )
    .unwrap();
    tx.execute_batch(
        "DROP TRIGGER attachment_text_delete; DROP TRIGGER attachment_revision_messages_update",
    )
    .unwrap();
    stage_lexical_initialization(&mut tx).unwrap();
    assert_eq!(
        tx.query_row("SELECT value FROM search_index_state", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "1"
    );
    assert_eq!(tx.query_row("SELECT COUNT(*) FROM attachment_search_fts WHERE attachment_search_fts MATCH 'existing'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    tx.execute("DELETE FROM attachment_search_text", [])
        .unwrap();
    assert_eq!(tx.query_row("SELECT COUNT(*) FROM attachment_search_fts WHERE attachment_search_fts MATCH 'existing'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    tx.rollback().unwrap();
}

#[test]
fn actual_missing_attachment_index_refuses_to_claim_existing_text_indexed() {
    let mut db = fixture();
    let mut tx = db.transaction().unwrap();
    stage_lexical_initialization(&mut tx).unwrap();
    tx.execute(
        "INSERT INTO attachment_search_text VALUES('a','fixture','m',0,'existing text')",
        [],
    )
    .unwrap();
    tx.execute_batch("DROP TABLE attachment_search_fts")
        .unwrap();
    assert!(matches!(
        stage_lexical_initialization(&mut tx),
        Err(SearchStructureError::AttachmentFts(_))
    ));
    assert_eq!(
        tx.query_row("SELECT COUNT(*) FROM attachment_search_text", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    tx.rollback().unwrap();
}

#[test]
fn actual_older_lexical_catalogue_initializes_missing_attachment_block() {
    let mut db = fixture();
    let mut tx = db.transaction().unwrap();
    stage_lexical_initialization(&mut tx).unwrap();
    let names: Vec<String> = {
        let mut stmt=tx.prepare("SELECT name FROM main.sqlite_schema WHERE type='trigger' AND (name GLOB 'attachment_text_*' OR name GLOB 'attachment_revision_*')").unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    for name in names {
        tx.execute_batch(&format!("DROP TRIGGER {}", name)).unwrap();
    }
    tx.execute_batch("DROP TABLE attachment_search_fts; DROP TABLE attachment_search_text; DROP TABLE attachment_search_revision").unwrap();
    tx.execute("UPDATE search_index_state SET value='1'", [])
        .unwrap();
    stage_lexical_initialization(&mut tx).unwrap();
    assert_eq!(
        tx.query_row("SELECT value FROM search_index_state", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "1"
    );
    assert_eq!(
        tx.query_row("SELECT COUNT(*) FROM attachment_search_text", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    tx.rollback().unwrap();
}
