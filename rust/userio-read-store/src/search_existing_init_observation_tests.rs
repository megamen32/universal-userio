use super::super::begin_search_normalization_custody;
use super::*;
use crate::{
    contact_search_triggers::stage_contact_search_triggers,
    search_document_base_schema::create_search_document_base,
    search_message_triggers::stage_search_message_triggers,
    search_relational_base_schema::{
        attachment_fts_base_schema::{
            attachment_cleanup_revision_structure::stage_attachment_cleanup_revision_structure,
            stage_attachment_fts_base_schema,
        },
        stage_search_relational_base_schema,
    },
};
use rusqlite::{types::Value, Connection};

pub(crate) fn fixture() -> Connection {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    crate::ordinary_message_base_schema::stage_ordinary_message_base(&tx).unwrap();
    crate::conversation_schema_migration::migrate_conversation_account_ref_schema(&mut tx).unwrap();
    crate::conversation_schema_migration::migrate_conversation_schema(&mut tx).unwrap();
    crate::contact_draft_base_schema::create_contact_draft_base(&mut tx).unwrap();
    tx.commit().unwrap();
    crate::message_read_schema_migration::migrate_existing_message_read_schema(&mut db).unwrap();
    let mut tx = db.transaction().unwrap();
    stage_search_relational_base_schema(&mut tx).unwrap();
    create_search_document_base(&mut tx).unwrap();
    stage_contact_search_triggers(&mut tx).unwrap();
    stage_search_message_triggers(&mut tx).unwrap();
    stage_attachment_fts_base_schema(&mut tx).unwrap();
    stage_attachment_cleanup_revision_structure(&mut tx).unwrap();
    tx.remove_function("userio_search_text", 1).unwrap();
    tx.commit().unwrap();
    db
}
fn scalar_exists(db: &Connection) -> bool {
    db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_function_list WHERE name='userio_search_text' COLLATE NOCASE)",[],|r|r.get(0)).unwrap()
}

#[test]
fn exact_marker_types_branch_observed_without_corpus_or_marker_mutation() {
    use ExistingSearchInitializationBranch::*;
    for (marker, expected) in [
        (None, WriterNeeded(WriterNeededReason::MissingMarker)),
        (
            Some(Value::Text("0".into())),
            LegacyStructureSkip(ObservedLegacyMarker::ExactZero),
        ),
        (
            Some(Value::Text("1".into())),
            LegacyStructureSkip(ObservedLegacyMarker::ExactOne),
        ),
        (
            Some(Value::Text(" 1".into())),
            WriterNeeded(WriterNeededReason::InvalidMarker),
        ),
        (
            Some(Value::Blob(vec![b'1'])),
            WriterNeeded(WriterNeededReason::InvalidMarker),
        ),
    ] {
        let mut db = fixture();
        if let Some(value) = marker {
            db.execute(
                "INSERT INTO search_index_state VALUES('text_backfill_complete',?1)",
                [value],
            )
            .unwrap();
        }
        let changes: i64 = db
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap();
        let custody = begin_search_normalization_custody(&mut db).unwrap();
        let observed = custody.observe_existing_initialization().unwrap();
        assert_eq!(observed.branch, expected);
        assert!(observed
            .missing
            .contains(&ExistingSearchInitializationBlocker::MissingActualCorpusSnapshot));
        custody.close().unwrap();
        assert!(!scalar_exists(&db));
        assert_eq!(
            db.query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            changes
        );
    }
}

#[test]
fn valid_marker_without_complete_catalogue_refuses_and_cleanup_is_preserved() {
    let mut db = fixture();
    db.execute_batch(
        "INSERT INTO search_index_state VALUES('text_backfill_complete','1');
        DROP TRIGGER attachment_text_change;",
    )
    .unwrap();
    let custody = begin_search_normalization_custody(&mut db).unwrap();
    assert!(matches!(
        custody.observe_existing_initialization(),
        Err(ExistingSearchInitializationError::Catalogue(_))
    ));
    custody.close().unwrap();
    assert!(!scalar_exists(&db));
    assert_eq!(
        db.query_row(
            "SELECT value FROM search_index_state WHERE key='text_backfill_complete'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "1"
    );
}

#[test]
fn prior_scalar_not_replaced_or_removed_by_existing_branch() {
    let mut db = fixture();
    crate::search_text_udf::register_search_text_udf(&db).unwrap();
    assert!(matches!(
        begin_search_normalization_custody(&mut db),
        Err(super::super::NormalizationCustodyError::PriorRegistration)
    ));
    assert!(scalar_exists(&db));
    db.remove_function("userio_search_text", 1).unwrap();
}
