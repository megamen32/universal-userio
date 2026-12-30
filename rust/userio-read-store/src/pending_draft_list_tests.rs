use super::*;
use rusqlite::Connection;

fn reference() -> Value {
    serde_json::from_str(include_str!("../tests/fixtures/pending_draft_list_reference.json")).unwrap()
}

/// Build the exact fictional post-expiry state observed by the Python
/// reference. Only fixture setup writes; the read is then query-only.
/// This does not claim that Rust performed or verified a runtime expiry.
pub(super) fn fixture(reference: &Value) -> ReadStore {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/pending_draft_list_seed.sql")).unwrap();
    db.execute("DELETE FROM drafts", []).unwrap();
    for row in reference["post_expiry_drafts"].as_array().unwrap() {
        db.execute(
            "INSERT INTO drafts VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                row[0].as_str().unwrap(), row[1].as_str().unwrap(),
                row[2].as_str().unwrap(), row[3].as_str().unwrap(),
                row[4].as_str().unwrap(), row[5].as_f64().unwrap(),
                row[6].as_str().unwrap(),
            ],
        ).unwrap();
    }
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    ReadStore { connection: db }
}

#[test]
fn exact_python_pending_response_from_observed_fixture_after_expiry() {
    let reference = reference();
    let store = fixture(&reference);
    let account = AdmittedOwner::from_admission("owner-a").unwrap();
    let proof = CompletedPendingDraftExpiry { owner: &account, store: &store };
    let before: i64 = store.connection.query_row("SELECT total_changes()", [], |r| r.get(0)).unwrap();
    for case in reference["cases"].as_array().unwrap() {
        let read = if case["read"] == true {
            ReadCapabilityFact::Enabled
        } else {
            ReadCapabilityFact::Disabled
        };
        let admitted = AdmittedPendingDraftList { owner: &account, read };
        if read == ReadCapabilityFact::Disabled {
            assert!(matches!(
                store.pending_drafts_after_expiry(&admitted, None, 100),
                Err(PendingDraftListError::ReadCapabilityDisabled)
            ));
            assert_eq!(case["python_response"]["status"], 403);
            continue;
        }
        let limit = case["selected_limit"].as_i64().unwrap();
        let reply = store.pending_drafts_after_expiry(&admitted, Some(&proof), limit).unwrap();
        assert_eq!(reply, case["python_response"]["body"], "{}", case["name"]);
        for draft in reply["drafts"].as_array().unwrap() {
            assert_eq!(draft["status"], "proposed");
            assert!(draft.get("receipt").is_none());
            assert!(draft.get("outbox_receipt").is_none());
        }
    }
    let admitted = AdmittedPendingDraftList { owner: &account, read: ReadCapabilityFact::Enabled };
    assert_eq!(
        store.pending_drafts_after_expiry(&admitted, Some(&proof), i64::MIN).unwrap(),
        store.pending_drafts_after_expiry(&admitted, Some(&proof), 1).unwrap()
    );
    assert_eq!(
        store.pending_drafts_after_expiry(&admitted, Some(&proof), i64::MAX).unwrap(),
        store.pending_drafts_after_expiry(&admitted, Some(&proof), 200).unwrap()
    );
    let after: i64 = store.connection.query_row("SELECT total_changes()", [], |r| r.get(0)).unwrap();
    assert_eq!(after, before);
}

#[test]
fn read_capability_and_exact_expiry_fact_are_required_before_select() {
    // No schema: an actual SELECT must fail with Storage, never an empty
    // list. A missing/mismatched admission or expiry must refuse first.
    let store = ReadStore { connection: Connection::open_in_memory().unwrap() };
    let other_store = ReadStore { connection: Connection::open_in_memory().unwrap() };
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let other_owner = AdmittedOwner::from_admission("owner-b").unwrap();
    let same_name_other_fact = AdmittedOwner::from_admission("owner-a").unwrap();
    let admitted = |read| AdmittedPendingDraftList { owner: &owner, read };
    let wrong_owner = CompletedPendingDraftExpiry { owner: &other_owner, store: &store };
    let wrong_instance = CompletedPendingDraftExpiry { owner: &same_name_other_fact, store: &store };
    let wrong_store = CompletedPendingDraftExpiry { owner: &owner, store: &other_store };
    let exact = CompletedPendingDraftExpiry { owner: &owner, store: &store };
    assert!(matches!(
        store.pending_drafts_after_expiry(&admitted(ReadCapabilityFact::Disabled), None, 100),
        Err(PendingDraftListError::ReadCapabilityDisabled)
    ));
    assert!(matches!(
        store.pending_drafts_after_expiry(&admitted(ReadCapabilityFact::Unverified), Some(&exact), 100),
        Err(PendingDraftListError::ReadCapabilityUnverified)
    ));
    let admitted = admitted(ReadCapabilityFact::Enabled);
    assert!(matches!(
        store.pending_drafts_after_expiry(&admitted, None, 100),
        Err(PendingDraftListError::MissingVerifiedExpiry)
    ));
    for wrong in [&wrong_owner, &wrong_instance, &wrong_store] {
        assert!(matches!(
            store.pending_drafts_after_expiry(&admitted, Some(wrong), 100),
            Err(PendingDraftListError::ExpiryScopeMismatch)
        ));
    }
    assert!(matches!(
        store.pending_drafts_after_expiry(&admitted, Some(&exact), 100),
        Err(PendingDraftListError::Storage(_))
    ));
}
