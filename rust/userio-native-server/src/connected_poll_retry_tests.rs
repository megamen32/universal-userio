use super::*;
use serde_json::{json, Value};

#[test]
fn actual_legacy_retry_reference() {
    let fixture: Value =
        serde_json::from_str(include_str!("../tests/fixtures/connected_poll_retry.json")).unwrap();
    let mut policy = ConnectedPollRetry::default();
    for step in fixture.as_array().unwrap() {
        let key = PollSnapshotKey {
            owner: step["owner"].as_str().unwrap(),
            account: step["account"].as_str().unwrap(),
            provider: step["provider"].as_str().unwrap(),
        };
        match step["action"].as_str().unwrap() {
            "due" => assert_eq!(
                policy.due(&key, step["now"].as_f64().unwrap()).unwrap(),
                if step["due"] == true {
                    DueObservation::Due
                } else {
                    DueObservation::Deferred
                }
            ),
            "failure" => policy
                .observe(
                    &key,
                    PollObservation::FailedAt(step["now"].as_f64().unwrap()),
                )
                .unwrap(),
            "complete" => policy.observe(&key, PollObservation::Completed).unwrap(),
            _ => panic!("fixture action"),
        }
        let actual: Vec<_> = policy
            .retry_after
            .iter()
            .flat_map(|(owner, accounts)| {
                accounts
                    .iter()
                    .map(move |(account, until)| json!([owner, account, until]))
            })
            .collect();
        assert_eq!(json!(actual), step["deadlines"], "{step}");
    }
}

#[test]
fn malformed_time_or_pair_cannot_change_existing_deadline() {
    let mut policy = ConnectedPollRetry::default();
    let key = PollSnapshotKey {
        owner: "fictional-owner",
        account: "fictional-account",
        provider: "max",
    };
    policy
        .observe(&key, PollObservation::FailedAt(1.0))
        .unwrap();
    assert_eq!(
        policy.observe(&key, PollObservation::FailedAt(f64::NAN)),
        Err(IncoherentFacts)
    );
    assert_eq!(policy.due(&key, 60.9).unwrap(), DueObservation::Deferred);
    assert_eq!(policy.due(&key, 61.0).unwrap(), DueObservation::Due);
    assert_eq!(policy.due(&key, -1.0), Err(IncoherentFacts));
    let invalid = PollSnapshotKey {
        owner: "",
        account: "fictional-account",
        provider: "max",
    };
    assert_eq!(
        policy.observe(&invalid, PollObservation::Completed),
        Err(IncoherentFacts)
    );
    assert_eq!(policy.due(&key, 60.9).unwrap(), DueObservation::Deferred);
}
