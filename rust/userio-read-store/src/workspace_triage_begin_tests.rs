use super::*;
use serde_json::json;
fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/workspace_triage_begin.sql"))
        .unwrap();
    db
}
fn begin(
    db: &mut Connection,
    owner: &AdmittedOwner<'_>,
    event: i64,
    request: &str,
    now: f64,
    retry: bool,
) -> Result<BeginReceipt, BeginError> {
    begin_workspace_triage(
        db,
        owner,
        ReadCapabilityFact::Enabled,
        event,
        request,
        retry,
        now,
    )
}
#[test]
fn first_claim_duplicate_and_stale_retry_only_for_same_owner() {
    let mut db = fixture();
    let a = AdmittedOwner::from_admission("a").unwrap();
    let b = AdmittedOwner::from_admission("b").unwrap();
    let first = begin(&mut db, &a, 1, " r ", 10., false).unwrap();
    assert!(first.should_run);
    assert_eq!(
        first.record,
        json!({"event_seq":1,"request_id":"r","status":"running","attempts":1,"drafts":[],"retryable":false,"send_state":"none"})
    );
    assert!(begin(&mut db, &b, 1, "r", 11., false).unwrap().should_run);
    assert!(!begin(&mut db, &a, 1, "r", 129., false).unwrap().should_run);
    let retry = begin(&mut db, &a, 1, "r", 130., false).unwrap();
    assert!(retry.should_run);
    assert_eq!(retry.record["attempts"], 2);
    assert!(matches!(
        begin(&mut db, &a, 2, "r", 131., false),
        Err(BeginError::RequestConflict)
    ));
    assert!(matches!(
        begin(&mut db, &a, 1, "r2", 131., false),
        Err(BeginError::RequestConflict)
    ));
    assert_eq!(
        db.query_row(
            "SELECT attempts FROM workspace_triage WHERE user_id='b'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}
#[test]
fn completed_reuse_is_owner_exact_and_review_only_retries_on_error() {
    let mut db = fixture();
    let a = AdmittedOwner::from_admission("a").unwrap();
    begin(&mut db, &a, 1, "r", 10., false).unwrap();
    db.execute("UPDATE workspace_triage SET status='completed',result_json='{}',draft_ids_json='[\"d\"]' WHERE user_id='a'",[]).unwrap();
    let result = begin(&mut db, &a, 1, "r", 300., true).unwrap();
    assert!(!result.should_run);
    assert_eq!(
        result.record["drafts"],
        json!([{"id":"d","body":"fixture answer","status":"proposed"}])
    );
    db.execute("UPDATE workspace_triage SET status='review',last_error='fixture failure' WHERE user_id='a'",[]).unwrap();
    assert!(!begin(&mut db, &a, 1, "r", 301., false).unwrap().should_run);
    assert!(begin(&mut db, &a, 1, "r", 302., true).unwrap().should_run);
}
#[test]
fn refusal_or_projection_failure_never_commits() {
    let mut db = fixture();
    let a = AdmittedOwner::from_admission("a").unwrap();
    let missing = AdmittedOwner::from_admission("missing").unwrap();
    assert!(matches!(
        begin(&mut db, &missing, 1, "r", 10., false),
        Err(BeginError::EventNotFound)
    ));
    assert!(matches!(
        begin_workspace_triage(
            &mut db,
            &a,
            ReadCapabilityFact::Unverified,
            1,
            "r",
            false,
            10.
        ),
        Err(BeginError::ReadDenied)
    ));
    db.execute(
        "INSERT INTO user_preferences VALUES('a','capability:read','off',0)",
        [],
    )
    .unwrap();
    assert!(matches!(
        begin(&mut db, &a, 1, "r", 10., false),
        Err(BeginError::ReadDenied)
    ));
    db.execute("DELETE FROM user_preferences", []).unwrap();
    db.execute_batch("CREATE TRIGGER broken_begin AFTER INSERT ON workspace_triage BEGIN UPDATE workspace_triage SET attempts=99 WHERE user_id=NEW.user_id AND event_seq=NEW.event_seq; END;").unwrap();
    assert!(matches!(
        begin(&mut db, &a, 1, "r", 10., false),
        Err(BeginError::UnexpectedReadback)
    ));
    assert_eq!(
        db.query_row("SELECT count(*) FROM workspace_triage", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    db.execute_batch("DROP TRIGGER broken_begin;").unwrap();
    begin(&mut db, &a, 1, "r", 10., false).unwrap();
    db.execute(
        "UPDATE workspace_triage SET draft_ids_json='[\"missing\"]' WHERE user_id='a'",
        [],
    )
    .unwrap();
    assert!(matches!(
        begin(&mut db, &a, 1, "r", 131., false),
        Err(BeginError::Projection)
    ));
    assert_eq!(
        db.query_row(
            "SELECT attempts FROM workspace_triage WHERE user_id='a'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn automatic_wait_then_terminal_replay_without_beginning_new_work(){
    let mut db=fixture();
    db.execute_batch("ALTER TABLE workspace_events ADD COLUMN queued_at REAL NOT NULL DEFAULT 100;
        CREATE TABLE workspace_batches(user_id TEXT,leader_seq INTEGER,event_seq INTEGER);").unwrap();
    let owner=AdmittedOwner::from_admission("a").unwrap();
    // Staged caller supplies its separate reader. This age/replay test
    // uses the same synthetic connection only for the precommit contract.
    let reader=Connection::open_in_memory().unwrap();
    let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
    let waiting=stage_automatic_triage(&tx,&reader,&owner,1,"r",2,399.).unwrap();
    assert_eq!(waiting.body,json!({"ok":true,"event_seq":1,"request_id":"r","status":"pending","retryable":true,"drafts":[]}));
    assert!(waiting.expected.is_none());tx.commit().unwrap();
    assert_eq!(db.query_row("SELECT COUNT(*) FROM workspace_triage",[],|row|row.get::<_,i64>(0)).unwrap(),0);
    begin(&mut db,&owner,1,"r",400.,false).unwrap();
    db.execute("UPDATE workspace_triage SET status='completed',result_json='{}' WHERE user_id='a' AND event_seq=1",[]).unwrap();
    let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
    let replay=stage_automatic_triage(&tx,&reader,&owner,1,"r",2,500.).unwrap();
    assert_eq!(replay.body["status"],"completed");
    assert_eq!(replay.body["attempts"],1);tx.commit().unwrap();
    let tx=db.transaction_with_behavior(TransactionBehavior::Immediate).unwrap();
    assert!(matches!(stage_automatic_triage(&tx,&reader,&owner,1,"conflict",2,500.),Err(BeginError::RequestConflict)));
    tx.rollback().unwrap();
}
