use super::*;
use rusqlite::{params, Connection};
use serde_json::json;

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/workspace_triage_feedback_complete.sql"
    ))
    .unwrap();
    db
}
fn owner() -> AdmittedOwner<'static> {
    AdmittedOwner::from_admission("owner-a").unwrap()
}
fn admission() -> ObservedFeedback<'static> {
    ObservedFeedback {
        owner_id: "owner-a",
        send_gate: Some(true),
        event_seq: 1,
        request_id: "req",
        status: Some("completed"),
        actor: Some("mcp:fixture"),
    }
}
fn clocks() -> FeedbackTimes {
    FeedbackTimes {
        feedback_at: 12.0,
        updated_at: 13.0,
        expiry_now: 3000000.0,
        rule_now: 14.0,
        revision_now: 15.0,
    }
}
fn scalar(db: &Connection, sql: &str) -> String {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}
fn count(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}
fn assert_original(db: &Connection) {
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM workspace_triage WHERE feedback_label IS NOT NULL"
        ),
        0
    );
    assert_eq!(count(db, "SELECT COUNT(*) FROM drafts"), 3);
    assert_eq!(count(db, "SELECT COUNT(*) FROM draft_context_snapshots"), 2);
    assert_eq!(
        scalar(
            db,
            "SELECT action FROM workspace_chat_rules WHERE user_id='owner-a'"
        ),
        "allow"
    );
    assert_eq!(
        scalar(
            db,
            "SELECT reason FROM workspace_exclusions WHERE user_id='owner-a'"
        ),
        "old-exclusion"
    );
    assert_eq!(
        count(db, "SELECT COUNT(*) FROM workspace_events WHERE eligible=1"),
        4
    );
    assert_eq!(scalar(db,"SELECT value FROM user_preferences WHERE user_id='owner-a' AND key='workspace_policy_revision'"),"4");
}

#[test]
fn complete_ignore_feedback_expiry_and_deny_rule_commit_exact_result() {
    let mut db = fixture();
    let owner = owner();
    let expiry = AdmittedDraftExpiry::for_synthetic_fixture(&owner);
    let response = complete_feedback(
        &mut db,
        &owner,
        &admission(),
        Some(&expiry),
        &json!({"event_seq":1,"request_id":" req ","label":"ignore_chat"}),
        clocks(),
    )
    .unwrap();
    assert_eq!(
        response,
        json!({"ok":true,"event_seq":1,"request_id":"req",
        "feedback":{"label":"ignore_chat","actor":"mcp:fixture","at":12.0}})
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM drafts WHERE user_id='owner-a' AND id='old'"
        ),
        0
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM drafts WHERE user_id='owner-b' AND id='old'"
        ),
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT draft_ids_json FROM workspace_triage WHERE user_id='owner-a'"
        ),
        r#"["fresh"]"#
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM draft_context_snapshots WHERE user_id='owner-a'"
        ),
        0
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT action FROM workspace_chat_rules WHERE user_id='owner-a'"
        ),
        "ignore"
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT action FROM workspace_chat_rules WHERE user_id='owner-b'"
        ),
        "allow"
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM workspace_events WHERE eligible=0"
        ),
        2
    );
    assert_eq!(scalar(&db,"SELECT value FROM user_preferences WHERE user_id='owner-a' AND key='workspace_policy_revision'"),"5");
    assert_eq!(scalar(&db,"SELECT value FROM user_preferences WHERE user_id='owner-b' AND key='workspace_policy_revision'"),"8");
}

#[test]
fn complete_feedback_without_actual_expiry_scope_or_failed_policy_readback_rolls_back() {
    let mut db = fixture();
    let owner = owner();
    let expiry = AdmittedDraftExpiry::for_synthetic_fixture(&owner);
    let args = json!({"event_seq":1,"request_id":"req","label":"ignore_chat"});
    assert!(complete_feedback(&mut db, &owner, &admission(), None, &args, clocks()).is_err());
    assert_original(&db);
    let detached_owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let detached_expiry = AdmittedDraftExpiry::for_synthetic_fixture(&detached_owner);
    assert!(complete_feedback(
        &mut db,
        &owner,
        &admission(),
        Some(&detached_expiry),
        &args,
        clocks()
    )
    .is_err());
    assert_original(&db);
    db.execute_batch(
        "CREATE TRIGGER sabotage_rule AFTER UPDATE ON workspace_chat_rules WHEN NEW.user_id='owner-a'
         BEGIN UPDATE workspace_chat_rules SET action='allow' WHERE user_id=NEW.user_id AND conversation_id=NEW.conversation_id; END;"
    ).unwrap();
    assert!(complete_feedback(
        &mut db,
        &owner,
        &admission(),
        Some(&expiry),
        &args,
        clocks()
    )
    .is_err());
    assert_original(&db);
    db.execute_batch("DROP TRIGGER sabotage_rule; DELETE FROM workspace_events WHERE seq=1;")
        .unwrap();
    assert!(complete_feedback(
        &mut db,
        &owner,
        &admission(),
        Some(&expiry),
        &args,
        clocks()
    )
    .is_err());
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM workspace_triage WHERE feedback_label IS NOT NULL"
        ),
        0
    );
    assert_eq!(count(&db, "SELECT COUNT(*) FROM drafts"), 3);
}

#[test]
fn ordinary_feedback_preserves_policy_but_validates_existing_projection() {
    let mut db = fixture();
    let owner = owner();
    let expiry = AdmittedDraftExpiry::for_synthetic_fixture(&owner);
    db.execute(
        "UPDATE workspace_triage SET result_json='malformed' WHERE user_id='owner-a'",
        params![],
    )
    .unwrap();
    let args = json!({"event_seq":1,"request_id":"req","label":"important"});
    assert!(complete_feedback(
        &mut db,
        &owner,
        &admission(),
        Some(&expiry),
        &args,
        clocks()
    )
    .is_err());
    assert_original(&db);
    db.execute_batch("UPDATE workspace_triage SET result_json='{}' WHERE user_id='owner-a'")
        .unwrap();
    let result = complete_feedback(
        &mut db,
        &owner,
        &admission(),
        Some(&expiry),
        &args,
        clocks(),
    )
    .unwrap();
    assert_eq!(result["feedback"]["label"], "important");
    assert_eq!(
        scalar(
            &db,
            "SELECT action FROM workspace_chat_rules WHERE user_id='owner-a'"
        ),
        "allow"
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM workspace_events WHERE eligible=1"
        ),
        4
    );
    assert_eq!(scalar(&db,"SELECT value FROM user_preferences WHERE user_id='owner-a' AND key='workspace_policy_revision'"),"4");
}
