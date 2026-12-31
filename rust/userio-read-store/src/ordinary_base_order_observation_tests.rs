use super::*;
use rusqlite::Connection;

const EXPECTED: &[OrdinaryBaseStage] = &[
    OrdinaryBaseStage::Conversations,
    OrdinaryBaseStage::PhoneAliases,
    OrdinaryBaseStage::ContactAddressAliasesEmpty,
    OrdinaryBaseStage::Messages,
    OrdinaryBaseStage::PollObservations,
    OrdinaryBaseStage::MessageIndexes,
    OrdinaryBaseStage::WorkspaceEvents,
    OrdinaryBaseStage::WorkspaceClaimsEmpty,
    OrdinaryBaseStage::WorkspaceTriageEmpty,
    OrdinaryBaseStage::SecretaryJobs,
    OrdinaryBaseStage::WorkspacePolicyEmpty,
    OrdinaryBaseStage::ContactDraft,
    OrdinaryBaseStage::ReconciliationEvents,
    OrdinaryBaseStage::ReconciliationLeaseEmpty,
    OrdinaryBaseStage::TaskMandateOperationsEmpty,
    OrdinaryBaseStage::TaskQualificationClaimsEmpty,
    OrdinaryBaseStage::DraftConversationIndex,
    OrdinaryBaseStage::DraftContext,
    OrdinaryBaseStage::IdentityReplyRulesEmpty,
    OrdinaryBaseStage::ProviderAccounts,
    OrdinaryBaseStage::EnrollmentChannelRoutesEmpty,
    OrdinaryBaseStage::MessageAttachments,
    OrdinaryBaseStage::AiSearchSettingsEmpty,
    OrdinaryBaseStage::UserPreferences,
    OrdinaryBaseStage::WebhookSettingsEmpty,
    OrdinaryBaseStage::ConversationSummariesEmpty,
];

const EXPECTED_OBJECTS: &[&str] = &[
    "conversations",
    "phone_conversation_aliases",
    "contact_address_aliases",
    "messages",
    "poll_observations_v1",
    "messages_conversation_idx",
    "messages_source_freshness_idx",
    "workspace_events",
    "workspace_events_user_seq_idx",
    "workspace_claims",
    "workspace_claims_user_status_idx",
    "workspace_claim_log",
    "workspace_claim_log_event_idx",
    "workspace_triage_settings",
    "workspace_triage",
    "workspace_triage_status_idx",
    "conversation_secretary_jobs",
    "conversation_secretary_jobs_status_idx",
    "workspace_exclusions",
    "workspace_exclusions_user_source_idx",
    "workspace_policy_defaults",
    "workspace_chat_rules",
    "contact_names",
    "drafts",
    "draft_delivery_reconciliation_events",
    "draft_delivery_reconciliation_events_idx",
    "draft_delivery_reconciliation_leases",
    "task_mandates",
    "task_mandates_active_idx",
    "task_mandate_operations",
    "task_mandate_operations_count_idx",
    "task_contact_identity_bindings",
    "task_contact_qualifications",
    "task_contact_qualification_identity_idx",
    "task_mandate_qualifications",
    "task_mandate_draft_claims",
    "task_mandate_draft_claim_operation_idx",
    "drafts_conversation_idx",
    "draft_context_snapshots",
    "draft_reply_origins",
    "identities",
    "reply_rules",
    "provider_accounts",
    "legacy_default_account_enrollments",
    "channel_routes",
    "message_attachments",
    "user_ai_settings",
    "user_search_settings",
    "user_preferences",
    "user_webhook_settings",
    "conversation_summaries",
    "conversation_summaries_updated_idx",
];

fn catalogue(db: &Connection) -> Vec<(String, Option<String>)> {
    let mut statement = db
        .prepare("SELECT name,sql FROM main.sqlite_schema ORDER BY name")
        .unwrap();
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
}

fn exists(db: &Connection, name: &str) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1)",
        [name],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn all_52_fixed_base_objects_in_exact_legacy_order_without_later_objects() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    let (observed, marker) = stage_subset(&mut tx).unwrap();
    assert_eq!(observed.as_slice(), EXPECTED);
    assert_eq!(marker, 0);
    let mut statement = tx
        .prepare(
            "SELECT name FROM main.sqlite_schema
        WHERE sql IS NOT NULL AND name NOT LIKE 'sqlite_%' ORDER BY rowid",
        )
        .unwrap();
    let rows = statement.query_map([], |r| r.get::<_, String>(0)).unwrap();
    let actual = rows.collect::<rusqlite::Result<Vec<_>>>().unwrap();
    assert_eq!(
        actual.iter().map(String::as_str).collect::<Vec<_>>(),
        EXPECTED_OBJECTS
    );
    assert_eq!(actual.len(), 52);
    drop(statement);
    for name in ["telegram_read_state", "search_index_state", "users"] {
        assert!(!exists(&tx, name), "{name}");
    }
    tx.rollback().unwrap();
    assert!(catalogue(&db).is_empty());
}

#[test]
fn observation_always_returns_incomplete_after_rollback_and_keeps_marker() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA main.user_version=7").unwrap();
    let before = catalogue(&db);
    let tx = db.transaction().unwrap();
    let blocked = observe_ordinary_base(tx).unwrap();
    assert_eq!(blocked.observed.as_slice(), EXPECTED);
    assert_eq!(blocked.missing, MISSING);
    assert_eq!(blocked.unchanged_marker, 7);
    assert_eq!(catalogue(&db), before);
    assert_eq!(
        db.query_row("PRAGMA main.user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        7
    );
}

#[test]
fn late_malformed_table_rolls_back_earlier_stages() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE user_preferences(user_id TEXT,key TEXT)")
        .unwrap();
    let before = catalogue(&db);
    let tx = db.transaction().unwrap();
    assert!(matches!(
        observe_ordinary_base(tx),
        Err(OrdinaryBaseObservationError::StageFailed(
            OrdinaryBaseStage::UserPreferences
        ))
    ));
    assert_eq!(catalogue(&db), before);
    assert!(!exists(&db, "conversations"));
    assert!(!exists(&db, "provider_accounts"));
    assert!(!exists(&db, "workspace_policy_defaults"));
    assert!(db.is_autocommit());
}

#[test]
fn compatible_existing_shape_is_preserved_after_observation() {
    let mut db = Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    stage_conversations_base(&tx).unwrap();
    tx.commit().unwrap();
    let before = catalogue(&db);
    let tx = db.transaction().unwrap();
    assert_eq!(
        observe_ordinary_base(tx).unwrap().observed.as_slice(),
        EXPECTED
    );
    assert_eq!(catalogue(&db), before);
}

#[test]
fn empty_policy_stage_is_in_exact_order_and_failure_rolls_back_earlier_base() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_subset(&mut tx).unwrap();
    let mut statement = tx
        .prepare(
            "SELECT name FROM main.sqlite_schema WHERE name IN
            ('conversation_secretary_jobs_status_idx','workspace_exclusions',
             'workspace_exclusions_user_source_idx','workspace_policy_defaults',
             'workspace_chat_rules','contact_names') ORDER BY rowid",
        )
        .unwrap();
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap();
    let actual = rows.collect::<rusqlite::Result<Vec<_>>>().unwrap();
    assert_eq!(
        actual,
        [
            "conversation_secretary_jobs_status_idx",
            "workspace_exclusions",
            "workspace_exclusions_user_source_idx",
            "workspace_policy_defaults",
            "workspace_chat_rules",
            "contact_names"
        ]
    );
    drop(statement);
    let count: i64 = tx
        .query_row(
            "SELECT (SELECT count(*) FROM workspace_exclusions)
               +(SELECT count(*) FROM workspace_policy_defaults)
               +(SELECT count(*) FROM workspace_chat_rules)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    tx.rollback().unwrap();
    assert!(catalogue(&db).is_empty());

    db.execute_batch(
        "PRAGMA main.user_version=7;
        CREATE TABLE workspace_policy_defaults(user_id TEXT)",
    )
    .unwrap();
    let before = catalogue(&db);
    let tx = db.transaction().unwrap();
    assert!(matches!(
        observe_ordinary_base(tx),
        Err(OrdinaryBaseObservationError::StageFailed(
            OrdinaryBaseStage::WorkspacePolicyEmpty
        ))
    ));
    assert_eq!(catalogue(&db), before);
    assert!(!exists(&db, "conversations"));
    assert!(!exists(&db, "workspace_exclusions"));
    assert_eq!(
        db.query_row("PRAGMA main.user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        7
    );
}

#[test]
fn actual_stage_holds_same_incomplete_transaction_then_explicitly_rolls_back() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA main.user_version=7").unwrap();
    let before = catalogue(&db);
    let tx = db.transaction().unwrap();
    let pending = stage_ordinary_base(tx).unwrap();
    assert_eq!(pending.observed(), EXPECTED);
    assert_eq!(
        pending.missing(),
        &[
            MissingBasePhase::AuthOwnerBootstrapAndLegacyProof,
            MissingBasePhase::RemainingAdditivePolicyAndDerivedSourcePhases,
            MissingBasePhase::PostBaseConstructorAndWritableCustody
        ]
    );
    assert!(!pending.transaction.is_autocommit());
    assert!(exists(
        &pending.transaction,
        "conversation_summaries_updated_idx"
    ));
    assert!(exists(
        &pending.transaction,
        "workspace_claim_log_event_idx"
    ));
    assert!(exists(&pending.transaction, "contact_address_aliases"));
    assert!(exists(
        &pending.transaction,
        "task_mandate_draft_claim_operation_idx"
    ));
    assert!(exists(&pending.transaction, "user_webhook_settings"));
    let incomplete = pending.rollback().unwrap();
    assert_eq!(incomplete.unchanged_marker, 7);
    assert_eq!(catalogue(&db), before);
}

#[test]
fn incomplete_stage_drop_cannot_commit_even_if_caller_selected_commit_on_drop() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    tx.set_drop_behavior(rusqlite::DropBehavior::Commit);
    let pending = stage_ordinary_base(tx).unwrap();
    assert!(exists(&pending.transaction, "conversations"));
    drop(pending);
    assert!(catalogue(&db).is_empty());
    assert!(db.is_autocommit());
}

#[test]
fn actual_stage_late_summary_conflict_rolls_back_all_prior_base_objects() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "PRAGMA main.user_version=7; CREATE TABLE conversation_summaries(user_id TEXT)",
    )
    .unwrap();
    let before = catalogue(&db);
    let tx = db.transaction().unwrap();
    assert!(matches!(
        stage_ordinary_base(tx),
        Err(OrdinaryBaseObservationError::StageFailed(
            OrdinaryBaseStage::ConversationSummariesEmpty
        ))
    ));
    assert_eq!(catalogue(&db), before);
    assert!(!exists(&db, "conversations"));
    assert!(!exists(&db, "workspace_claim_log"));
    assert!(!exists(&db, "user_ai_settings"));
    assert_eq!(
        db.query_row("PRAGMA main.user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        7
    );
}

#[test]
fn actual_ordinary_additives_hold_same_pending_transaction_and_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA main.user_version=7").unwrap();
    let before = catalogue(&db);
    let tx = db.transaction().unwrap();
    let pending = stage_ordinary_base(tx).unwrap().stage_additives().unwrap();
    assert_eq!(
        pending.observed(),
        &[
            OrdinaryAdditiveStage::TaskEndpointMetadata,
            OrdinaryAdditiveStage::SearchLimits,
            OrdinaryAdditiveStage::TaskImmutableTriggers,
            OrdinaryAdditiveStage::ConversationAccountRef,
            OrdinaryAdditiveStage::ConversationAccountRefRecovery,
            OrdinaryAdditiveStage::ConversationKindPeer,
            OrdinaryAdditiveStage::WorkspaceReconciled,
            OrdinaryAdditiveStage::AttachmentMetadata,
            OrdinaryAdditiveStage::MessageHistoryMetadata,
            OrdinaryAdditiveStage::DraftMetadata,
            OrdinaryAdditiveStage::SecretaryMetadata,
        ]
    );
    assert_eq!(
        pending.missing(),
        &[
            MissingOrdinaryAdditivePhase::LaterPolicyAndDerivedPhases
        ]
    );
    assert_eq!(
        pending
            .base
            .transaction
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE type='trigger'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        12
    );
    for (table, column) in [
        ("conversations", "account_ref"),
        ("conversations", "conversation_kind"),
        ("conversations", "peer_id"),
        ("drafts", "schedule_date"),
        ("drafts", "media_ids"),
        ("messages", "provider_reply_to"),
        ("messages", "provider_thread_id"),
    ] {
        let exists: bool = pending
            .base
            .transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)",
                [table, column],
                |r| r.get(0),
            )
            .unwrap();
        assert!(exists);
    }
    let outcome = pending.rollback().unwrap();
    assert_eq!(outcome.base.unchanged_marker, 7);
    assert_eq!(outcome.missing, MISSING_ADDITIVES);
    assert_eq!(catalogue(&db), before);
}

#[test]
fn late_additive_metadata_failure_rolls_back_even_earlier_base_and_additions() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA main.user_version=7").unwrap();
    let tx = db.transaction().unwrap();
    let pending = stage_ordinary_base(tx).unwrap();
    pending
        .transaction
        .execute_batch("ALTER TABLE drafts ADD COLUMN schedule_date TEXT")
        .unwrap();
    assert!(matches!(
        pending.stage_additives(),
        Err(OrdinaryBaseObservationError::AdditiveStageFailed(
            OrdinaryAdditiveStage::DraftMetadata
        ))
    ));
    assert!(catalogue(&db).is_empty());
    assert_eq!(
        db.query_row("PRAGMA main.user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        7
    );
}

#[test]
fn staged_additives_drop_never_commit_incomplete_constructor() {
    let mut db = Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    let pending = stage_ordinary_base(tx).unwrap().stage_additives().unwrap();
    assert!(exists(&pending.base.transaction, "conversations"));
    drop(pending);
    assert!(catalogue(&db).is_empty());
}

#[test]
fn immutable_trigger_metadata_conflict_rolls_back_entire_pending_base() {
    let mut db = Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    let pending = stage_ordinary_base(tx).unwrap();
    pending
        .transaction
        .execute_batch(
            "CREATE TRIGGER task_mandates_immutable_update
        BEFORE UPDATE ON task_mandates BEGIN SELECT 1; END",
        )
        .unwrap();
    assert!(matches!(
        pending.stage_additives(),
        Err(OrdinaryBaseObservationError::AdditiveStageFailed(
            OrdinaryAdditiveStage::TaskImmutableTriggers
        ))
    ));
    assert!(catalogue(&db).is_empty());
}


#[test]
fn actual_pending_constructor_executes_account_ref_before_later_phases_and_rolls_back() {
    let mut db=Connection::open_in_memory().unwrap();
    db.execute_batch("PRAGMA user_version=7").unwrap();
    let pending=stage_ordinary_base(db.transaction().unwrap()).unwrap();
    pending.transaction.execute_batch(
        "INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled)
         VALUES('a','sms','sms','fixture',1,1,'fixture',1),('b','other','sms','fixture',1,1,'fixture',0);
         INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at)
         VALUES('a','chat','key','route','sms','sender',0),('b','chat','key','route','sms','sender',0);"
    ).unwrap();
    let pending=pending.stage_additives().unwrap();
    let rows: Vec<_> = {
        let mut q=pending.base.transaction.prepare("SELECT user_id,account_ref FROM conversations ORDER BY user_id").unwrap();
        let mapped=q.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).unwrap();
        mapped.collect::<Result<_,_>>().unwrap()
    };
    assert_eq!(rows,vec![("a".to_owned(),"sms".to_owned()),("b".to_owned(),"".to_owned())]);
    assert!(pending.missing().contains(&MissingOrdinaryAdditivePhase::LaterPolicyAndDerivedPhases));
    pending.rollback().unwrap();
    assert!(catalogue(&db).is_empty());
    assert_eq!(db.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),7);
}

#[test]
fn actual_existing_owner_legacy_conversion_copies_only_selected_owner_and_rolls_back() {
    let mut db=Connection::open_in_memory().unwrap();
    let mut tx=db.transaction().unwrap();
    crate::auth_base_schema::stage_auth_schema(&mut tx).unwrap();
    tx.execute_batch("INSERT INTO users(id,username,password_salt,password_hash,password_iterations,role,created_at,updated_at,auth_kind) VALUES('fixture-owner','fixture',X'00',X'00',1,'owner',1,1,'password'); INSERT INTO settings VALUES('service_owner_user_id','fixture-owner'); CREATE TABLE conversations(id TEXT PRIMARY KEY,conversation_key TEXT,route_id TEXT,source TEXT,sender TEXT,identity_id TEXT,response_mode TEXT,updated_at REAL); INSERT INTO conversations VALUES('c','key','route','telegram','sender','identity','approve',2); CREATE TABLE messages(source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,received_at REAL,seen_at REAL,PRIMARY KEY(source,message_id)); INSERT INTO messages VALUES('telegram','m','c','sender','fictional',2,NULL);").unwrap();
    tx.commit().unwrap();
    let tx=db.transaction().unwrap();
    let pending=stage_ordinary_base_with_owner(tx,"fixture-owner").unwrap();
    assert!(!pending.missing().contains(&MissingBasePhase::AuthOwnerBootstrapAndLegacyProof));
    assert_eq!(pending.transaction.query_row("SELECT user_id,body FROM messages",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).unwrap(),("fixture-owner".to_owned(),"fictional".to_owned()));
    // Every conversion shadow must be gone, but the canonical ordinary
    // enrollment table is itself named legacy_default_account_enrollments.
    let legacy_named: Vec<(String, String)> = {
        let mut query = pending.transaction.prepare(
            "SELECT type,name FROM main.sqlite_schema WHERE name LIKE 'legacy_%' ORDER BY type,name"
        ).unwrap();
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    };
    assert_eq!(legacy_named, vec![("table".to_owned(), "legacy_default_account_enrollments".to_owned())]);
    assert_eq!(pending.transaction.query_row("SELECT COUNT(*) FROM main.legacy_default_account_enrollments",[],|r|r.get::<_,i64>(0)).unwrap(),0);

    // SQLite may leave an empty internal TEMP after ALTER. Whether it
    // does or not, the held fixed effect must work but may not admit
    // arbitrary schemas or objects.
    use crate::ordinary_message_base_schema::{stage_messages_base, OrdinaryMessageBaseError};
    let databases: Vec<(String, String)> = {
        let mut query = pending.transaction.prepare("PRAGMA database_list").unwrap();
        let rows = query.query_map([], |r| Ok((r.get(1)?, r.get(2)?))).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    };
    let pristine = vec![("main".to_owned(), "".to_owned())];
    let internal_temp = vec![("main".to_owned(), "".to_owned()), ("temp".to_owned(), "".to_owned())];
    assert!(databases == pristine || databases == internal_temp);
    if databases == internal_temp {
        assert!(!pending.transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM temp.sqlite_schema)", [], |r| r.get::<_, bool>(0)
        ).unwrap());
    }
    assert!(stage_messages_base(&pending.transaction).is_ok());
    assert!(!crate::migration_stage_file_matches(&pending.transaction));

    // A foreign anonymous handle has the identical empty TEMP shape, but
    // never receives the original pending transaction's scoped admission.
    let mut other = Connection::open_in_memory().unwrap();
    // Materialize the empty TEMP explicitly so the refusal cannot pass
    // merely because this SQLite build did not initialize it upon ALTER.
    other.execute_batch("CREATE TABLE main.fixture(id); ALTER TABLE main.fixture RENAME TO new_fixture; CREATE TEMP TABLE scope_probe(id); DROP TABLE temp.scope_probe;").unwrap();
    let foreign = other.transaction().unwrap();
    assert!(foreign.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='temp' AND file='')",
        [], |r| r.get::<_, bool>(0)).unwrap());
    assert!(!foreign.query_row(
        "SELECT EXISTS(SELECT 1 FROM temp.sqlite_schema)", [], |r| r.get::<_, bool>(0)).unwrap());
    assert!(matches!(stage_messages_base(&foreign),
        Err(OrdinaryMessageBaseError::NotIsolatedTransaction)));
    foreign.rollback().unwrap();

    // Neither anonymous attachments nor user-defined TEMP objects may
    // enter any fixed constructor effect, even on the held handle.
    pending.transaction.execute_batch("CREATE TEMP TABLE unexpected(id)").unwrap();
    assert!(matches!(stage_messages_base(&pending.transaction),
        Err(OrdinaryMessageBaseError::NotIsolatedTransaction)));
    pending.transaction.execute_batch("DROP TABLE temp.unexpected; ATTACH DATABASE ':memory:' AS unexpected").unwrap();
    assert!(matches!(stage_messages_base(&pending.transaction),
        Err(OrdinaryMessageBaseError::NotIsolatedTransaction)));
    pending.transaction.execute_batch("DETACH DATABASE unexpected").unwrap();

    pending.rollback().unwrap();
    assert_eq!(db.query_row("SELECT body FROM messages",[],|r|r.get::<_,String>(0)).unwrap(),"fictional");
    // Even on a build that discards TEMP upon rollback, explicitly
    // materialize the same empty TEMP shape on the same connection. The
    // prior witness must not survive into this new transaction.
    db.execute_batch("CREATE TEMP TABLE scope_expiry_probe(id); DROP TABLE temp.scope_expiry_probe;").unwrap();
    let later = db.transaction().unwrap();
    assert!(later.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='temp' AND file='')",
        [], |r| r.get::<_, bool>(0)).unwrap());
    assert!(!later.query_row(
        "SELECT EXISTS(SELECT 1 FROM temp.sqlite_schema)", [], |r| r.get::<_, bool>(0)).unwrap());
    assert!(matches!(stage_messages_base(&later),
        Err(OrdinaryMessageBaseError::NotIsolatedTransaction)));
    later.rollback().unwrap();
    assert_eq!(db.query_row("SELECT COUNT(*) FROM pragma_table_info('messages') WHERE name='user_id'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}

#[test]
fn actual_wrong_selected_owner_never_mutates_legacy_or_bootstraps() {
    let mut db=Connection::open_in_memory().unwrap();
    let mut tx=db.transaction().unwrap();
    crate::auth_base_schema::stage_auth_schema(&mut tx).unwrap();
    tx.execute_batch("INSERT INTO users(id,username,password_salt,password_hash,password_iterations,role,created_at,updated_at,auth_kind) VALUES('fixture-owner','fixture',X'00',X'00',1,'owner',1,1,'password'); INSERT INTO settings VALUES('service_owner_user_id','fixture-owner'); CREATE TABLE conversations(id TEXT PRIMARY KEY);").unwrap();
    tx.commit().unwrap();
    let tx=db.transaction().unwrap();
    assert!(stage_ordinary_base_with_owner(tx,"different").is_err());
    assert_eq!(db.query_row("SELECT value FROM settings WHERE key='service_owner_user_id'",[],|r|r.get::<_,String>(0)).unwrap(),"fixture-owner");
    assert_eq!(db.query_row("SELECT COUNT(*) FROM main.sqlite_schema WHERE name='legacy_conversations'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}

#[test]
fn actual_legacy_resume_conflict_keeps_both_rows_and_original_owner() {
    let mut db=Connection::open_in_memory().unwrap();
    let mut tx=db.transaction().unwrap();
    crate::auth_base_schema::stage_auth_schema(&mut tx).unwrap();
    tx.execute_batch("INSERT INTO users(id,username,password_salt,password_hash,password_iterations,role,created_at,updated_at,auth_kind) VALUES('fixture-owner','fixture',X'00',X'00',1,'owner',1,1,'password'); INSERT INTO settings VALUES('service_owner_user_id','fixture-owner');").unwrap();
    stage_subset(&mut tx).unwrap();
    tx.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at) VALUES('fixture-owner','c','key','route','telegram','current','identity','approve',2); CREATE TABLE legacy_conversations(id TEXT PRIMARY KEY,conversation_key TEXT,route_id TEXT,source TEXT,sender TEXT,identity_id TEXT,response_mode TEXT,updated_at REAL); INSERT INTO legacy_conversations VALUES('c','key','route','telegram','old','identity','approve',2);").unwrap();
    tx.commit().unwrap();
    let tx=db.transaction().unwrap();
    assert!(matches!(stage_ordinary_base_with_owner(tx,"fixture-owner"),Err(OrdinaryBaseObservationError::OwnerLegacyFailed(_))));
    assert_eq!(db.query_row("SELECT sender FROM conversations",[],|r|r.get::<_,String>(0)).unwrap(),"current");
    assert_eq!(db.query_row("SELECT sender FROM legacy_conversations",[],|r|r.get::<_,String>(0)).unwrap(),"old");
}
