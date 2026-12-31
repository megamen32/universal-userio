use super::super::{ObservedFeedback, PendingContinuation};
use super::*;
use rusqlite::{params, Connection};
use serde_json::json;

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/workspace_triage_feedback_store.sql"
    ))
    .unwrap();
    db
}

fn feedback(
    db: &Connection,
    user: &str,
    event: i64,
) -> (Option<String>, Option<String>, Option<f64>, f64) {
    db.query_row(
        "SELECT feedback_label,feedback_actor,feedback_at,updated_at FROM workspace_triage WHERE user_id=?1 AND event_seq=?2",
        params![user,event],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
    ).unwrap()
}

fn observed<'a>(
    owner: &'a str,
    event: i64,
    request: &'a str,
    status: &'a str,
    actor: &'a str,
) -> ObservedFeedback<'a> {
    ObservedFeedback {
        owner_id: owner,
        send_gate: Some(true),
        event_seq: event,
        request_id: request,
        status: Some(status),
        actor: Some(actor),
    }
}

#[test]
fn feedback_commit_readback_is_exact_and_ignore_chat_remains_pending() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let stage = observed("owner-a", 1, "req", "completed", "mcp:fixture");
    let result = store_feedback(
        &mut db,
        &owner,
        &stage,
        &json!({"event_seq":1,"request_id":" req ","label":"important"}),
        12.0,
        13.0,
    )
    .unwrap();
    assert_eq!(result.pending, PendingContinuation::FeedbackReadback);
    assert_eq!(
        feedback(&db, "owner-a", 1),
        (
            Some("important".into()),
            Some("mcp:fixture".into()),
            Some(12.0),
            13.0
        )
    );
    let repeat = store_feedback(
        &mut db,
        &owner,
        &stage,
        &json!({"event_seq":1,"request_id":"req","label":"important"}),
        14.0,
        15.0,
    )
    .unwrap();
    assert_eq!(repeat.feedback_at, 14.0);
    let next = store_feedback(
        &mut db,
        &owner,
        &stage,
        &json!({"event_seq":1,"request_id":"req","label":"ignore_chat","actor":"spoof"}),
        16.0,
        17.0,
    )
    .unwrap();
    assert_eq!(
        next.pending,
        PendingContinuation::FeedbackThenEventAndChatRule
    );
    assert_eq!(
        feedback(&db, "owner-a", 1),
        (
            Some("ignore_chat".into()),
            Some("mcp:fixture".into()),
            Some(16.0),
            17.0
        )
    );
    assert_eq!(feedback(&db, "owner-b", 1), (None, None, None, 3.0));
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM workspace_chat_rules", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn write_refuses_stale_status_owner_send_gate_and_bad_readback() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let good = observed("owner-a", 1, "req", "completed", "mcp:fixture");
    let args = json!({"event_seq":1,"request_id":"req","label":"important"});
    let before = feedback(&db, "owner-a", 1);
    let foreign = observed("owner-b", 1, "req", "completed", "mcp:fixture");
    let stale = observed("owner-a", 2, "req2", "completed", "mcp:fixture");
    let spoof = observed("owner-a", 1, "req", "completed", "client:fake");
    assert!(store_feedback(&mut db, &owner, &foreign, &args, 12.0, 13.0).is_err());
    assert!(store_feedback(
        &mut db,
        &owner,
        &stale,
        &json!({"event_seq":2,"request_id":"req2","label":"important"}),
        12.0,
        13.0
    )
    .is_err());
    assert!(store_feedback(&mut db, &owner, &spoof, &args, 12.0, 13.0).is_err());
    db.execute_batch("INSERT INTO user_preferences VALUES ('owner-a','capability:send','off',0)")
        .unwrap();
    assert!(store_feedback(&mut db, &owner, &good, &args, 12.0, 13.0).is_err());
    assert_eq!(feedback(&db, "owner-a", 1), before);
    db.execute_batch(
        "DELETE FROM user_preferences WHERE user_id='owner-a' AND key='capability:send';
         CREATE TRIGGER sabotage_feedback AFTER UPDATE ON workspace_triage WHEN NEW.user_id='owner-a'
         BEGIN UPDATE workspace_triage SET feedback_label='wrong' WHERE user_id=NEW.user_id AND event_seq=NEW.event_seq; END;"
    ).unwrap();
    assert!(store_feedback(&mut db, &owner, &good, &args, 12.0, 13.0).is_err());
    assert_eq!(feedback(&db, "owner-a", 1), before);
    db.execute_batch("DROP TRIGGER sabotage_feedback; PRAGMA query_only=ON;")
        .unwrap();
    assert!(store_feedback(&mut db, &owner, &good, &args, 12.0, 13.0).is_err());
    assert_eq!(feedback(&db, "owner-a", 1), before);
}
