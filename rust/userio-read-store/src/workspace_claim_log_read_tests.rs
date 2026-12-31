use super::*;
use rusqlite::Connection;
fn fixture() -> ReadStore {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/workspace_claim_log_read.sql"
    ))
    .unwrap();
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    ReadStore { connection: db }
}
#[test]
fn exact_visible_claim_and_ordered_attempts_only() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let result = store
        .workspace_claim_log_read(&owner, 7, ReadCapabilityFact::Enabled)
        .unwrap();
    assert_eq!(
        result,
        json!({"ok":true,"claim":{"event_seq":7,"worker_id":"toy-worker","status":"claimed",
        "lease_expires_at":50.5,"attempts":2,"claimed_at":1.25,"updated_at":9.5,"completed_at":null,"last_error":null},
        "log":[
          {"id":1,"event_seq":7,"worker_id":"toy-worker","action":"claim","at":1.25,"detail":"toy detail"},
          {"id":5,"event_seq":7,"worker_id":"toy-worker","action":"renew","at":9.5,"detail":null}
        ]})
    );
    assert!(!result.to_string().contains("never-output"));
}
#[test]
fn foreign_orphan_invalid_and_read_refusals() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let absent = AdmittedOwner::from_admission("absent").unwrap();
    assert!(matches!(
        store.workspace_claim_log_read(&absent, 7, ReadCapabilityFact::Enabled),
        Err(ClaimLogReadError::ClaimNotFound)
    ));
    assert!(matches!(
        store.workspace_claim_log_read(&owner, 999, ReadCapabilityFact::Enabled),
        Err(ClaimLogReadError::ClaimNotFound)
    ));
    for event in [0, -1] {
        assert!(matches!(
            store.workspace_claim_log_read(&owner, event, ReadCapabilityFact::Enabled),
            Err(ClaimLogReadError::InvalidEvent)
        ));
    }
    let empty = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    for read in [ReadCapabilityFact::Disabled, ReadCapabilityFact::Unverified] {
        assert!(matches!(
            empty.workspace_claim_log_read(&owner, 7, read),
            Err(ClaimLogReadError::Read(_))
        ));
    }
}
