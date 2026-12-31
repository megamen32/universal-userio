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
