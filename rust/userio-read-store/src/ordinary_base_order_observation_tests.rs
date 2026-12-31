use super::*;
use rusqlite::Connection;

const EXPECTED: &[OrdinaryBaseStage] = &[
    OrdinaryBaseStage::Conversations,
    OrdinaryBaseStage::PhoneAliases,
    OrdinaryBaseStage::Messages,
    OrdinaryBaseStage::PollObservations,
    OrdinaryBaseStage::MessageIndexes,
    OrdinaryBaseStage::WorkspaceEvents,
    OrdinaryBaseStage::SecretaryJobs,
    OrdinaryBaseStage::WorkspacePolicyEmpty,
    OrdinaryBaseStage::ContactDraft,
    OrdinaryBaseStage::ReconciliationEvents,
    OrdinaryBaseStage::DraftContext,
    OrdinaryBaseStage::ProviderAccounts,
    OrdinaryBaseStage::MessageAttachments,
    OrdinaryBaseStage::UserPreferences,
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
fn exact_subset_stages_all_expected_objects_without_unported_ones() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    let (observed, marker) = stage_subset(&mut tx).unwrap();
    assert_eq!(observed.as_slice(), EXPECTED);
    assert_eq!(marker, 0);
    for name in [
        "conversations",
        "phone_conversation_aliases",
        "messages",
        "poll_observations_v1",
        "messages_conversation_idx",
        "messages_source_freshness_idx",
        "workspace_events",
        "workspace_events_user_seq_idx",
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
        "draft_context_snapshots",
        "draft_reply_origins",
        "provider_accounts",
        "message_attachments",
        "user_preferences",
    ] {
        assert!(exists(&tx, name), "{name}");
    }
    for name in [
        "contact_address_aliases",
        "workspace_claims",
        "draft_delivery_reconciliation_leases",
        "telegram_read_state",
        "search_index_state",
    ] {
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
