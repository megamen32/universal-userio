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
            SecretaryLegacyRebuildOrCurrent,
            WorkspaceFlags,
            WorkspacePolicyRows,
            MessageReadColumns,
            MessageOutboxReceipt,
            UnreadIndex,
            TelegramState,
            WorkspaceEventBackfill,
            WorkspaceQueuedAtMetadata,
            WorkspaceQueueTimeAssignment,
            WorkspaceBatches,
            ConversationSummariesMaintenance,
            LexicalStructure,
            SemanticV1,
            SemanticV2,
            SemanticTriggers,
            AutoReplyRules
        ]
    );
    assert_eq!(pending.missing(), MISSING);
    assert!(pending.queued_at_metadata().added());
    let tx = &pending.additives.base.transaction;
    assert_eq!(tx.query_row("PRAGMA main.user_version",[],|r|r.get::<_,i64>(0)).unwrap(),1);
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
        1
    );
    assert!(!scalar_exists(tx));
    let receipt = pending.rollback().unwrap();
    assert_eq!(receipt.missing, MISSING);
    assert_eq!(receipt.additives.base.unchanged_marker,0);
    assert_eq!(db.query_row("PRAGMA main.user_version",[],|r|r.get::<_,i64>(0)).unwrap(),0);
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


fn legacy_secretary_fixture(db: &Connection) {
    db.execute_batch(
        "PRAGMA user_version=7;
         CREATE TABLE conversation_secretary_jobs (
          user_id TEXT NOT NULL,job_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
          event_seq INTEGER NOT NULL,triage_request_id TEXT NOT NULL,actor TEXT NOT NULL,
          status TEXT NOT NULL,worker_id TEXT,session_id TEXT,session_url TEXT,
          result_text TEXT,last_error TEXT,created_at REAL NOT NULL,updated_at REAL NOT NULL,
          PRIMARY KEY(user_id,job_id),UNIQUE(user_id,conversation_id,event_seq));
         INSERT INTO conversation_secretary_jobs(user_id,job_id,conversation_id,event_seq,triage_request_id,actor,status,result_text,created_at,updated_at)
         VALUES('fixture-owner','job','chat',1,'triage','actor','done','old result',1,2);"
    ).unwrap();
}

#[test]
fn actual_legacy_secretary_rows_rebuild_inside_pending_postbase_and_rollback() {
    let mut db=Connection::open_in_memory().unwrap();
    legacy_secretary_fixture(&db);
    let before=names(&db);
    let mut tx=db.transaction().unwrap();
    stage_auth_schema(&mut tx).unwrap();
    let pending=stage_ordinary_base(tx).unwrap();
    pending.transaction.execute_batch(
        "INSERT INTO workspace_events(seq,user_id,source,message_id,conversation_id)
         VALUES(1,'fixture-owner','telegram','event-message','chat');"
    ).unwrap();
    let pending=pending.stage_additives().unwrap().stage_postbase_fixed().unwrap();
    let retained=&pending.additives.base.transaction;
    // The successful fixed rebuild may leave SQLite's internal empty TEMP;
    // the same owned snapshot can continue without admitting foreign data.
    assert!(retained.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='temp' AND file='')",
        [], |r| r.get::<_, bool>(0)).unwrap());
    assert!(!retained.query_row(
        "SELECT EXISTS(SELECT 1 FROM temp.sqlite_schema)", [], |r| r.get::<_, bool>(0)).unwrap());
    assert!(!crate::migration_stage_file_matches(retained));
    let observed: (String,String,String,Option<String>,i64,String)=retained.query_row(
        "SELECT user_id,job_id,message_id,parent_job_id,attempt,result_text FROM conversation_secretary_jobs",
        [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)),
    ).unwrap();
    assert_eq!(observed,("fixture-owner".into(),"job".into(),"event-message".into(),None,1,"old result".into()));
    assert!(names(retained).iter().any(|name|name=="conversation_secretary_jobs_root_idx"));
    assert!(!names(retained).iter().any(|name|name=="legacy_conversation_secretary_jobs"));
    pending.rollback().unwrap();
    assert_eq!(names(&db),before);
    assert_eq!(db.query_row("SELECT result_text FROM conversation_secretary_jobs",[],|r|r.get::<_,String>(0)).unwrap(),"old result");
    assert_eq!(db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),7);
    assert!(!db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('conversation_secretary_jobs') WHERE name='parent_job_id')",[],|r|r.get::<_,bool>(0)).unwrap());
}


#[test]
fn actual_legacy_secretary_snapshot_with_owner_cannot_commit_selected_stage() {
    use crate::ordinary_base_order_observation::stage_ordinary_base_with_owner;
    let mut db = Connection::open_in_memory().unwrap();
    legacy_secretary_fixture(&db);
    let mut auth = db.transaction().unwrap();
    stage_auth_schema(&mut auth).unwrap();
    auth.execute_batch(
        "INSERT INTO users(id,username,password_salt,password_hash,password_iterations,role,created_at,updated_at,auth_kind)
         VALUES('fixture-owner','fixture',X'00',X'00',1,'owner',1,1,'password');
         INSERT INTO settings VALUES('service_owner_user_id','fixture-owner');"
    ).unwrap();
    auth.commit().unwrap();
    let before = names(&db);
    let pending = stage_ordinary_base_with_owner(db.transaction().unwrap(), "fixture-owner").unwrap();
    pending.transaction.execute_batch(
        "INSERT INTO workspace_events(seq,user_id,source,message_id,conversation_id)
         VALUES(1,'fixture-owner','telegram','event-message','chat');"
    ).unwrap();
    let pending = pending.stage_additives().unwrap().stage_postbase_fixed().unwrap();
    assert_eq!(pending.missing(), &[MissingPostBasePhase::WritableCustody]);
    assert!(pending.additives.base.transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='temp' AND file='')",
        [], |r| r.get::<_, bool>(0)).unwrap());
    assert!(matches!(pending.commit_selected_stage("fixture-owner"),
        Err(OrdinaryBaseObservationError::NotIsolated)));
    assert_eq!(names(&db), before);
    assert_eq!(db.query_row("SELECT result_text FROM conversation_secretary_jobs", [], |r| r.get::<_, String>(0)).unwrap(), "old result");
    assert_eq!(db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 7);
}

#[test]
fn actual_pending_constructor_writes_workspace_event_marker_and_queue_time_only_after_prior_marker() {
    let mut db=Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA user_version=7").unwrap();
    let mut tx=db.transaction().unwrap();
    stage_auth_schema(&mut tx).unwrap();
    tx.execute("INSERT INTO settings(key,value) VALUES('workspace_conversation_kind_backfilled_v1','1')",[]).unwrap();
    let pending=stage_ordinary_base(tx).unwrap();
    pending.transaction.execute_batch(
        "INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at)
         VALUES('fixture-owner','chat','key','route','sms','sender',0);
         INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at)
         VALUES('fixture-owner','sms','message','chat','sender','fixture body','incoming',1);"
    ).unwrap();
    let pending=pending.stage_additives().unwrap();
    pending.base.transaction.execute("UPDATE conversations SET conversation_kind='direct' WHERE id='chat'",[]).unwrap();
    let pending=pending.stage_postbase_fixed().unwrap();
    assert!(pending.observed().contains(&PostBaseStage::WorkspaceEventBackfill));
    assert!(pending.observed().contains(&PostBaseStage::WorkspaceQueueTimeAssignment));
    assert!(pending.missing().contains(&MissingPostBasePhase::WritableCustody));
    let retained=&pending.additives.base.transaction;
    let observed:(String,i64,f64)=retained.query_row("SELECT message_id,eligible,queued_at FROM workspace_events",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(observed.0,"message");
    assert_eq!(observed.1,1);
    assert!(observed.2.is_finite() && observed.2>0.0);
    assert!(retained.query_row("SELECT EXISTS(SELECT 1 FROM settings WHERE key='workspace_events_backfilled_v1')",[],|r|r.get::<_,bool>(0)).unwrap());
    pending.rollback().unwrap();
    assert!(names(&db).is_empty());
    assert_eq!(db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),7);
}


#[test]
fn actual_pending_constructor_executes_policy_then_event_markers_for_unmigrated_fixture() {
    let mut db=Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA user_version=7").unwrap();
    let mut tx=db.transaction().unwrap();
    stage_auth_schema(&mut tx).unwrap();
    let pending=stage_ordinary_base(tx).unwrap();
    pending.transaction.execute_batch(
        "INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at)
         VALUES('fixture-owner','chat','key','route','sms','sender',0);
         INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at)
         VALUES('fixture-owner','sms','message','chat','sender','fixture body','incoming',1);"
    ).unwrap();
    let pending=pending.stage_additives().unwrap().stage_postbase_fixed().unwrap();
    let retained=&pending.additives.base.transaction;
    assert_eq!(retained.query_row("SELECT conversation_kind FROM conversations",[],|r|r.get::<_,String>(0)).unwrap(),"direct");
    assert_eq!(retained.query_row("SELECT eligible FROM workspace_events",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    assert_eq!(retained.query_row("SELECT COUNT(*) FROM settings WHERE key IN ('workspace_conversation_kind_backfilled_v1','workspace_events_backfilled_v1') AND value='1'",[],|r|r.get::<_,i64>(0)).unwrap(),2);
    assert!(pending.missing().contains(&MissingPostBasePhase::WritableCustody));
    pending.rollback().unwrap();
    assert!(names(&db).is_empty());
    assert_eq!(db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),7);
}
