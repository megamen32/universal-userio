use super::*;
use serde_json::json;

fn row(id: &str, direction: &str) -> Value {
    json!({"id":id,"contact_number":"fixture","body":"","receivedAt":"1970-01-01T00:00:01Z","direction":direction})
}
fn page(rows: Vec<Value>, after: u64, pending: Vec<u64>, more: bool) -> Value {
    json!({"messages":rows,"next_after_id":after,"snapshot_id":22,"has_more":more,"pending_ids":pending})
}
#[test]
fn legacy_pending_page_and_late_message() {
    let cursor = HistoryCursor::from_existing_json(Some(
        r#"{"after_id":20,"snapshot_id":0,"initialized":true}"#,
    ))
    .unwrap();
    let one = observe_page(
        &cursor,
        &page(vec![row("sms-native:22", "incoming")], 22, vec![21], false),
        None,
    )
    .unwrap();
    assert!(!one.reconciliation());
    assert_eq!(one.messages[0].direction, HistoryDirection::Incoming);
    assert_eq!(one.messages[0].received_at, 1.0);
    let next = one
        .cursor_candidate(
            &cursor,
            &[ObservedDelivery {
                id: "sms-native:22",
                outcome: ObservedDeliveryOutcome::Confirmed,
            }],
        )
        .unwrap()
        .next;
    assert_eq!(
        next.request().relative_path,
        "/v1/history?after_id=22&snapshot_id=0&limit=100&pending_ids=21"
    );
    assert_eq!(next.request().timeout_seconds, 65);
    let late = observe_page(
        &next,
        &page(vec![row("sms-native:21", "outgoing")], 22, vec![], false),
        None,
    )
    .unwrap();
    let done = late
        .cursor_candidate(
            &next,
            &[ObservedDelivery {
                id: "sms-native:21",
                outcome: ObservedDeliveryOutcome::Confirmed,
            }],
        )
        .unwrap()
        .next;
    assert_eq!(done.after_id, 22);
    assert!(done.pending_ids.is_empty());
}
#[test]
fn initial_reconciliation_until_snapshot_complete_and_unknown_never_advances() {
    let cursor = HistoryCursor::from_existing_json(None).unwrap();
    let p = observe_page(
        &cursor,
        &page(
            vec![
                row("sms-native:20", "incoming"),
                row("sms-native:21", "failed"),
            ],
            20,
            vec![21, 22],
            true,
        ),
        None,
    )
    .unwrap();
    assert!(p.reconciliation());
    assert!(p.cursor_candidate(&cursor, &[]).is_err());
    for outcome in [
        ObservedDeliveryOutcome::Failed,
        ObservedDeliveryOutcome::Unknown,
    ] {
        assert!(p
            .cursor_candidate(
                &cursor,
                &[ObservedDelivery {
                    id: "sms-native:20",
                    outcome
                }]
            )
            .is_err());
    }
    assert!(p
        .cursor_candidate(
            &cursor,
            &[ObservedDelivery {
                id: "wrong",
                outcome: ObservedDeliveryOutcome::Confirmed
            }]
        )
        .is_err());
    let next = p
        .cursor_candidate(
            &cursor,
            &[ObservedDelivery {
                id: "sms-native:20",
                outcome: ObservedDeliveryOutcome::Confirmed,
            }],
        )
        .unwrap()
        .next;
    assert!(!next.initialized);
    assert_eq!(next.snapshot_id, 22);
    assert_eq!(
        next.request().relative_path,
        "/v1/history?after_id=20&snapshot_id=22&limit=100&pending_ids=21%2C22"
    );
    assert!(p
        .cursor_candidate(
            &next,
            &[ObservedDelivery {
                id: "sms-native:20",
                outcome: ObservedDeliveryOutcome::Confirmed
            }]
        )
        .is_err());
    let done = observe_page(&next, &page(vec![], 22, vec![], false), None)
        .unwrap()
        .cursor_candidate(&next, &[])
        .unwrap()
        .next;
    assert!(done.initialized);
    assert_eq!(done.snapshot_id, 0);
}
#[test]
fn malformed_and_duplicate_rows_refuse_entire_page() {
    let cursor = HistoryCursor::from_existing_json(None).unwrap();
    for raw in [
        r#"{"after_id":0,"initialized":false,"pending_ids":[true]}"#,
        r#"{"after_id":-1,"initialized":false}"#,
        r#"{"after_id":0,"initialized":false,"pending_ids":[0]}"#,
    ] {
        assert!(HistoryCursor::from_existing_json(Some(raw)).is_err());
    }
    assert!(observe_page(
        &cursor,
        &page(vec![row("other", "incoming")], 22, vec![], false),
        None
    )
    .is_err());
    assert!(observe_page(
        &cursor,
        &page(
            vec![
                row("sms-native:1", "incoming"),
                row("sms-native:1", "incoming")
            ],
            22,
            vec![],
            false
        ),
        None
    )
    .is_err());
    assert!(observe_page(&cursor, &page(vec![], 22, vec![0], false), None).is_err());
}
