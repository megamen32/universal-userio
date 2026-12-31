use super::*;
use rusqlite::Connection;
use serde_json::json;

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/workspace_claim_transition.sql"
    ))
    .unwrap();
    for owner in ["fixture-owner", "fixture-other"] {
        db.execute(
            "INSERT INTO workspace_claims VALUES(?1,7,'worker',?2,'claimed',50,2,1,1,NULL,NULL)",
            params![
                owner,
                format!("{:x}", Sha256::digest("ucl_fixture".as_bytes()))
            ],
        )
        .unwrap();
    }
    db
}

fn rows(db: &Connection, owner: &str) -> (String, f64, Option<f64>, Option<String>, i64) {
    db.query_row("SELECT status,lease_expires_at,completed_at,last_error,attempts FROM workspace_claims WHERE user_id=?1 AND event_seq=7",
        [owner], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap()
}

fn call(
    db: &mut Connection,
    owner: &AdmittedOwner<'_>,
    action: Transition<'_>,
    now: f64,
    worker: &str,
    token: &str,
    read: ReadCapabilityFact,
) -> Result<Value, TransitionError> {
    transition(db, owner, read, 7, worker, token, action, now)
}

#[test]
fn renewal_then_completion_preserves_attempts_and_other_owner() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let other = rows(&db, "fixture-other");
    let renewal = call(
        &mut db,
        &owner,
        Transition::Renew { lease_seconds: 30 },
        10.0,
        " worker ",
        "ucl_fixture",
        ReadCapabilityFact::Enabled,
    )
    .unwrap();
    assert_eq!(
        renewal,
        json!({"ok":true,"claim":{"event_seq":7,"worker_id":"worker","status":"claimed","lease_expires_at":40.0,"attempts":2,"completed_at":null,"detail":null}})
    );
    let finished = call(
        &mut db,
        &owner,
        Transition::Complete {
            detail: Some(" finished "),
        },
        11.0,
        "worker",
        "ucl_fixture",
        ReadCapabilityFact::Enabled,
    )
    .unwrap();
    assert_eq!(finished["claim"]["status"], "done");
    assert_eq!(
        rows(&db, "fixture-owner"),
        ("done".into(), 11.0, Some(11.0), None, 2)
    );
    assert_eq!(rows(&db, "fixture-other"), other);
    let history: Vec<String> = db
        .prepare("SELECT action FROM workspace_claim_log ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(history, ["renewed", "completed"]);
    assert!(matches!(
        call(
            &mut db,
            &owner,
            Transition::Fail { detail: None },
            12.0,
            "worker",
            "ucl_fixture",
            ReadCapabilityFact::Enabled
        ),
        Err(TransitionError::NotActive)
    ));
}

#[test]
fn wrong_token_worker_expiry_and_read_refusal_are_inert() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let before = rows(&db, "fixture-owner");
    for (worker, token, now, read) in [
        ("other", "ucl_fixture", 10.0, ReadCapabilityFact::Enabled),
        ("worker", "ucl_wrong", 10.0, ReadCapabilityFact::Enabled),
        ("worker", "ucl_fixture", 50.0, ReadCapabilityFact::Enabled),
        (
            "worker",
            "ucl_fixture",
            10.0,
            ReadCapabilityFact::Unverified,
        ),
    ] {
        assert!(call(
            &mut db,
            &owner,
            Transition::Complete { detail: None },
            now,
            worker,
            token,
            read
        )
        .is_err());
    }
    db.execute(
        "INSERT INTO user_preferences VALUES('fixture-owner','capability:read','off',0)",
        [],
    )
    .unwrap();
    assert!(matches!(
        call(
            &mut db,
            &owner,
            Transition::Complete { detail: None },
            10.0,
            "worker",
            "ucl_fixture",
            ReadCapabilityFact::Enabled
        ),
        Err(TransitionError::ReadDenied)
    ));
    assert_eq!(rows(&db, "fixture-owner"), before);
    assert_eq!(
        db.query_row("SELECT count(*) FROM workspace_claim_log", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn failure_readback_and_swallowed_receipt_roll_back() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    db.execute_batch("CREATE TRIGGER swallow_log BEFORE INSERT ON workspace_claim_log BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let before = rows(&db, "fixture-owner");
    assert!(matches!(
        call(
            &mut db,
            &owner,
            Transition::Fail {
                detail: Some(" failed ")
            },
            10.0,
            "worker",
            "ucl_fixture",
            ReadCapabilityFact::Enabled
        ),
        Err(TransitionError::UnexpectedReadback)
    ));
    assert_eq!(rows(&db, "fixture-owner"), before);
    db.execute_batch("DROP TRIGGER swallow_log;").unwrap();
    let reply = call(
        &mut db,
        &owner,
        Transition::Fail {
            detail: Some(" failed "),
        },
        10.0,
        "worker",
        "ucl_fixture",
        ReadCapabilityFact::Enabled,
    )
    .unwrap();
    assert_eq!(reply["claim"]["detail"], "failed");
    assert_eq!(
        rows(&db, "fixture-owner"),
        ("failed".into(), 10.0, Some(10.0), Some("failed".into()), 2)
    );
}
