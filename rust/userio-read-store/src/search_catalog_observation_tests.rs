use super::super::{
    attachment_fts_base_schema::{
        attachment_cleanup_revision_structure::stage_attachment_cleanup_revision_structure,
        stage_attachment_fts_base_schema,
    },
    stage_search_relational_base_schema,
};
use super::*;
use crate::{
    contact_search_triggers::stage_contact_search_triggers,
    search_document_base_schema::create_search_document_base,
    search_message_triggers::stage_search_message_triggers,
};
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

fn prepare_complete(tx: &mut Transaction<'_>) {
    stage_search_relational_base_schema(tx).unwrap();
    create_search_document_base(tx).unwrap();
    stage_contact_search_triggers(tx).unwrap();
    stage_search_message_triggers(tx).unwrap();
    stage_attachment_fts_base_schema(tx).unwrap();
    stage_attachment_cleanup_revision_structure(tx).unwrap();
    // Metadata observation must not certify or execute a scalar, even when
    // the exact structural definitions refer to it.
    tx.remove_function("userio_search_text", 1).unwrap();
}

fn metadata(db: &Connection) -> Vec<(String, String, Option<String>)> {
    let mut statement = db
        .prepare("SELECT name,type,sql FROM main.sqlite_schema ORDER BY name")
        .unwrap();
    let mapped = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    mapped.collect::<rusqlite::Result<_>>().unwrap()
}

fn changes(db: &Connection) -> i64 {
    db.query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn complete_empty_catalogue_observed_without_scalar_marker_or_writes() {
    let mut db = fixture();
    let before = metadata(&db);
    let mut tx = db.transaction().unwrap();
    prepare_complete(&mut tx);
    let schema = metadata(&tx);
    let version = schema_version(&tx).unwrap();
    let count = changes(&tx);
    let observation = observe_search_catalogue(&tx).unwrap();
    observation.recheck_for(&tx).unwrap();
    assert_eq!(metadata(&tx), schema);
    assert_eq!(schema_version(&tx).unwrap(), version);
    assert_eq!(changes(&tx), count);
    let markers: i64 = tx
        .query_row("SELECT count(*) FROM search_index_state", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(markers, 0);
    let scalar: i64 = tx
        .query_row(
            "SELECT count(*) FROM pragma_function_list WHERE name='userio_search_text'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(scalar, 0);
    drop(observation);
    tx.rollback().unwrap();
    assert_eq!(metadata(&db), before);
}

#[test]
fn partial_or_conflicting_catalogue_is_rejected_without_repair() {
    for ddl in ["DROP TRIGGER attachment_text_change",
        "DROP TRIGGER attachment_text_change; CREATE TRIGGER attachment_text_change AFTER UPDATE ON message_attachments BEGIN SELECT 1; END;",
        "DROP TRIGGER search_doc_insert"] {
        let mut db=fixture();
        let mut tx=db.transaction().unwrap();
        prepare_complete(&mut tx);
        tx.execute_batch(ddl).unwrap();
        let before=metadata(&tx);
        let version=schema_version(&tx).unwrap();
        let count=changes(&tx);
        assert!(observe_search_catalogue(&tx).is_err());
        assert_eq!(metadata(&tx),before);
        assert_eq!(schema_version(&tx).unwrap(),version);
        assert_eq!(changes(&tx),count);
        tx.rollback().unwrap();
    }
}

#[test]
fn absent_structural_block_is_not_created() {
    let mut db = fixture();
    let mut tx = db.transaction().unwrap();
    stage_search_relational_base_schema(&mut tx).unwrap();
    let before = metadata(&tx);
    assert!(matches!(
        observe_search_catalogue(&tx),
        Err(SearchCatalogueError::Document(_))
    ));
    assert_eq!(metadata(&tx), before);
}

#[test]
fn observation_is_same_transaction_and_stale_after_ddl() {
    let mut a = fixture();
    let mut b = fixture();
    let mut ta = a.transaction().unwrap();
    let mut tb = b.transaction().unwrap();
    prepare_complete(&mut ta);
    prepare_complete(&mut tb);
    assert_eq!(schema_version(&ta).unwrap(), schema_version(&tb).unwrap());
    let receipt = observe_search_catalogue(&ta).unwrap();
    assert!(matches!(
        receipt.recheck_for(&tb),
        Err(SearchCatalogueError::DifferentTransaction)
    ));
    ta.execute_batch("DROP TRIGGER attachment_text_change")
        .unwrap();
    assert!(matches!(
        receipt.recheck_for(&ta),
        Err(SearchCatalogueError::SchemaChanged)
    ));
    drop(receipt);
    ta.rollback().unwrap();
    tb.rollback().unwrap();
}
