use super::*;
use rusqlite::ErrorCode;
use serde_json::{json, Value};

const NOW: f64 = 300_000.0;

fn fixture(case: &Value) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/draft_edit_effect.sql"))
        .unwrap();
    if let Some(status) = case["target_status"].as_str() {
        db.execute(
            "INSERT INTO drafts VALUES ('owner-a','fixture-draft','fixture-chat','original body',?1,?2,'fixture receipt')",
            params![status, case["target_created_at"].as_f64().unwrap()],
        ).unwrap();
        db.execute("INSERT INTO draft_context_snapshots VALUES ('owner-a','fixture-draft','fixture-context')", []).unwrap();
        db.execute("INSERT INTO draft_reply_origins VALUES ('owner-a','fixture-draft','fixture-account')", []).unwrap();
    }
    if let Some(protected) = case["protected"].as_str() {
        db.execute(
            "INSERT INTO workspace_triage VALUES ('owner-a',2,?1,'fixture-draft',?2)",
            params!["[\"fixture-draft\"]", protected],
        ).unwrap();
    }
    match case["failure"].as_str() {
        Some("race") => db.execute_batch(include_str!("../tests/fixtures/draft_edit_effect_race.sql")).unwrap(),
        Some("commit_failure") => db.execute_batch(include_str!("../tests/fixtures/draft_edit_effect_commit_failure.sql")).unwrap(),
        None => (),
        _ => panic!("unexpected case mode"),
    }
    db
}

fn drafts(db: &Connection, owner: &str) -> Vec<Value> {
    let mut statement = db.prepare(
        "SELECT id,body,status,outbox_receipt FROM drafts WHERE user_id=?1 ORDER BY id"
    ).unwrap();
    let rows = statement.query_map(params![owner], |r| {
        Ok(json!([r.get::<_, String>(0)?, r.get::<_, String>(1)?,
                 r.get::<_, String>(2)?, r.get::<_, String>(3)?]))
    }).unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

fn triage(db: &Connection, owner: &str) -> Vec<Value> {
    let mut statement = db.prepare(
        "SELECT event_seq,draft_ids_json,selected_draft_id,send_state FROM workspace_triage
         WHERE user_id=?1 ORDER BY event_seq"
    ).unwrap();
    let rows = statement.query_map(params![owner], |r| {
        Ok(json!([r.get::<_, i64>(0)?, r.get::<_, String>(1)?,
                 r.get::<_, Option<String>>(2)?, r.get::<_, String>(3)?]))
    }).unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

fn ids(db: &Connection, sql: &str, owner: &str) -> Vec<String> {
    let mut statement = db.prepare(sql).unwrap();
    let rows = statement.query_map(params![owner], |r| r.get(0)).unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

fn context_ids(db: &Connection, owner: &str) -> Vec<String> {
    ids(db, "SELECT draft_id FROM draft_context_snapshots WHERE user_id=?1 ORDER BY draft_id", owner)
}

fn origin_ids(db: &Connection, owner: &str) -> Vec<String> {
    ids(db, "SELECT draft_id FROM draft_reply_origins WHERE user_id=?1 ORDER BY draft_id", owner)
}

fn response(result: Result<DraftEditProjection, DraftEditEffectError>) -> Value {
    match result {
        Ok(draft) => json!({
            "ok": true,
            "draft": {
                "id": draft.id, "conversation_id": draft.conversation_id,
                "body": draft.body, "status": draft.status,
                "receipt": draft.receipt, "replayed": draft.replayed,
            },
        }),
        Err(DraftEditEffectError::Plan(error)) => json!({
            "ok": false, "error_type": error.legacy_error_type(), "error": error.message(),
        }),
        Err(DraftEditEffectError::Storage(rusqlite::Error::SqliteFailure(code, message)))
            if code.code == ErrorCode::ConstraintViolation =>
        {
            json!({"ok":false,"error_type":"IntegrityError","error":message.unwrap_or_default()})
        }
        other => panic!("unexpected draft effect result: {:?}", other),
    }
}

#[test]
fn exact_existing_draft_edit_and_expiry_effect_on_disposable_memory() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/draft_edit_effect_cases.json"
    )).unwrap();
    for case in cases.as_array().unwrap() {
        let mut db = fixture(case);
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let admitted = AdmittedDraftEdit { owner: &owner, draft_id: "fixture-draft" };
        let expiry = AdmittedDraftExpiry::for_synthetic_fixture(&owner);
        let result = DraftEditEffect { connection: &mut db }.apply(
            &admitted, Some(&expiry), case["body"].as_str().unwrap(), NOW,
        );
        assert!(db.is_autocommit(), "{}", case["name"]);
        assert_eq!(
            json!({
                "response": response(result),
                // Read the real committed synthetic state after returning,
                // not the pure plan or a claimed rowcount.
                "owner_drafts": drafts(&db, "owner-a"),
                "owner_triage": triage(&db, "owner-a"),
                "context_ids": context_ids(&db, "owner-a"),
                "origin_ids": origin_ids(&db, "owner-a"),
                "guard_count": db.query_row("SELECT COUNT(*) FROM fixture_child", [], |r| r.get::<_, i64>(0)).unwrap(),
            }),
            case["expected"], "{}", case["name"]
        );
        assert_eq!(json!(drafts(&db, "owner-b")), json!([
            ["fixture-draft","foreign body","proposed","foreign receipt"],
        ]));
        assert_eq!(json!(triage(&db, "owner-b")), json!([
            [1,"[\"fixture-draft\"]","fixture-draft","none"],
        ]));
        assert_eq!(context_ids(&db, "owner-b"), vec!["fixture-draft"]);
        assert_eq!(origin_ids(&db, "owner-b"), vec!["fixture-draft"]);
    }
}

fn fresh_case() -> Value {
    json!({"target_status":"proposed","target_created_at":40801})
}

#[test]
fn missing_or_other_owner_expiry_fact_does_not_touch_either_owner() {
    let mut db = fixture(&fresh_case());
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let foreign = AdmittedOwner::from_admission("owner-b").unwrap();
    let admitted = AdmittedDraftEdit { owner: &owner, draft_id: "fixture-draft" };
    let foreign_expiry = AdmittedDraftExpiry::for_synthetic_fixture(&foreign);
    let initial_owner = drafts(&db, "owner-a");
    let initial_foreign = drafts(&db, "owner-b");
    let mut effect = DraftEditEffect { connection: &mut db };
    assert!(matches!(
        effect.apply(&admitted, None, "  ", NOW),
        Err(DraftEditEffectError::Plan(DraftEditError::BodyRequired))
    ));
    assert!(matches!(
        effect.apply(&admitted, None, "new", NOW),
        Err(DraftEditEffectError::MissingExpiryScope)
    ));
    assert!(matches!(
        effect.apply(&admitted, Some(&foreign_expiry), "new", NOW),
        Err(DraftEditEffectError::ExpiryScopeMismatch)
    ));
    assert_eq!(drafts(&db, "owner-a"), initial_owner);
    assert_eq!(drafts(&db, "owner-b"), initial_foreign);
    assert!(db.is_autocommit());
}

#[test]
fn malformed_expiry_and_attached_memory_refuse_before_edit() {
    let mut db = fixture(&fresh_case());
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let admitted = AdmittedDraftEdit { owner: &owner, draft_id: "fixture-draft" };
    let expiry = AdmittedDraftExpiry::for_synthetic_fixture(&owner);
    let initial_owner = drafts(&db, "owner-a");
    db.execute("UPDATE workspace_triage SET draft_ids_json='invalid' WHERE user_id='owner-a'", []).unwrap();
    assert!(matches!(
        (DraftEditEffect { connection: &mut db }).apply(&admitted, Some(&expiry), "new", NOW),
        Err(DraftEditEffectError::Expiry(DraftExpiryError::InvalidDraftIds))
    ));
    assert_eq!(drafts(&db, "owner-a"), initial_owner);
    assert!(db.is_autocommit());

    // Even an extra in-memory attached schema is outside this isolated fixture.
    db.execute_batch("ATTACH DATABASE ':memory:' AS other;").unwrap();
    assert!(matches!(
        (DraftEditEffect { connection: &mut db }).apply(&admitted, Some(&expiry), "new", NOW),
        Err(DraftEditEffectError::NotIsolatedMemory)
    ));
    assert_eq!(drafts(&db, "owner-a"), initial_owner);
    assert!(db.is_autocommit());
}
