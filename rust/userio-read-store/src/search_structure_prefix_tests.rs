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
