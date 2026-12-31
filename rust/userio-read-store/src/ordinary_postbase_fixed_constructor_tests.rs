use super::*;
use crate::{
    auth_base_schema::stage_auth_schema, ordinary_base_order_observation::stage_ordinary_base,
};
use rusqlite::Connection;

fn names(db: &Connection) -> Vec<String> {
    let mut s = db
        .prepare("SELECT name FROM main.sqlite_schema ORDER BY name")
        .unwrap();
    let rows = s.query_map([], |r| r.get(0)).unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}
fn scalar_exists(db: &Connection) -> bool {
    db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_function_list WHERE name='userio_search_text' COLLATE NOCASE)", [], |r| r.get(0)).unwrap()
}

#[test]
fn same_pending_fictional_constructor_stage_then_whole_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_auth_schema(&mut tx).unwrap();
    let pending = stage_ordinary_base(tx)
        .unwrap()
        .stage_additives()
        .unwrap()
        .stage_postbase_fixed()
        .unwrap();
    use PostBaseStage::*;
    assert_eq!(
        pending.observed(),
        &[
            IndexCleanup,
            ContactNames,
            SecretaryCurrentMetadata,
            WorkspaceFlags,
            MessageReadColumns,
            MessageOutboxReceipt,
            UnreadIndex,
            TelegramState,
            WorkspaceQueuedAtMetadata,
            WorkspaceBatches,
            LexicalStructure,
            SemanticV1,
            SemanticV2,
            SemanticTriggers
        ]
    );
    assert_eq!(pending.missing(), MISSING);
    assert!(pending.queued_at_metadata().added());
    let tx = &pending.additives.base.transaction;
    let catalogue = names(tx);
    for expected in [
        "conversation_secretary_jobs_root_idx",
        "messages_unread_conversation_idx",
        "telegram_read_state",
        "telegram_history_state",
        "workspace_batches",
        "search_documents",
        "search_vector_meta",
        "search_vector_queue_v2",
    ] {
        assert!(catalogue.iter().any(|name| name == expected), "{expected}");
    }
    assert_eq!(
        tx.query_row("SELECT COUNT(*) FROM search_index_state", [], |row| row
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(!scalar_exists(tx));
    let receipt = pending.rollback().unwrap();
    assert_eq!(receipt.missing, MISSING);
    assert!(receipt.queued_at_metadata_was_added);
    assert!(names(&db).is_empty());
    assert!(!scalar_exists(&db));
}

#[test]
fn late_semantic_conflict_rolls_back_earlier_structure_and_scalar() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE search_vector_meta(unexpected TEXT)")
        .unwrap();
    let before = names(&db);
    let mut tx = db.transaction().unwrap();
    stage_auth_schema(&mut tx).unwrap();
    let error = stage_ordinary_base(tx)
        .unwrap()
        .stage_additives()
        .unwrap()
        .stage_postbase_fixed()
        .err()
        .unwrap();
    assert!(matches!(
        error,
        OrdinaryBaseObservationError::PostBaseStageFailed(PostBaseStage::SemanticV1)
    ));
    assert_eq!(names(&db), before);
    assert!(!scalar_exists(&db));
}

#[test]
fn existing_scalar_is_neither_replaced_nor_removed_on_whole_rollback() {
    use crate::{
        search_relational_base_schema::search_structure_prefix::SearchStructureError,
        search_text_udf::register_search_text_udf,
    };
    let mut db = Connection::open_in_memory().unwrap();
    register_search_text_udf(&db).unwrap();
    let mut tx = db.transaction().unwrap();
    stage_auth_schema(&mut tx).unwrap();
    let error = stage_ordinary_base(tx)
        .unwrap()
        .stage_additives()
        .unwrap()
        .stage_postbase_fixed()
        .err()
        .unwrap();
    assert!(matches!(
        error,
        OrdinaryBaseObservationError::PostBaseLexicalFailed(
            SearchStructureError::ExistingScalarUnproved
        )
    ));
    assert!(names(&db).is_empty());
    assert!(scalar_exists(&db));
    db.remove_function("userio_search_text", 1).unwrap();
}
