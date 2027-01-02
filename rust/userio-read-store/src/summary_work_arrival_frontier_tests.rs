use super::*;

fn owner() -> AdmittedOwner<'static> {
    AdmittedOwner::from_admission("fictional-owner").unwrap()
}
fn chat() -> ConversationIdentity {
    ConversationIdentity {
        id: "chat".into(),
        source: "local".into(),
        account_ref: "account".into(),
        peer_id: "peer".into(),
    }
}
fn row(rowid: i64, time: f64, deleted: bool) -> MessageAnchorMetadata<'static> {
    MessageAnchorMetadata {
        owner: "fictional-owner",
        conversation_id: "chat",
        source: "local",
        message_id: match rowid {
            1 => "one",
            2 => "two",
            3 => "three",
            4 => "four",
            5 => "five",
            6 => "six",
            7 => "seven",
            _ => "other",
        },
        rowid,
        received_at: time,
        deleted_at: deleted.then_some(1.0),
    }
}
fn observation(cache: ObservedCache<'static>) -> SummaryWorkObservation<'static> {
    SummaryWorkObservation {
        owner: "fictional-owner",
        conversation_id: "chat",
        source: "local",
        account_ref: "account",
        account_ai_disabled: Some(false),
        cache_enabled: Some(true),
        post_retention_cache: Some(cache),
        token_budget: Some(100),
    }
}
fn request() -> AnchorRequest<'static> {
    AnchorRequest {
        message_id: "",
        source: "",
        rowid: Some(3),
    }
}
#[test]
fn legacy_late_history_does_not_skip_blocked_arrival() {
    let rows = [
        row(1, 1.0, false),
        row(2, 2.0, false),
        row(3, 5.0, false),
        row(4, 4.0, false),
        row(5, 6.0, false),
        row(6, 3.0, false),
        row(7, 99.0, true),
    ];
    let result = summary_work_metadata(
        &owner(),
        &chat(),
        request(),
        observation(ObservedCache::Absent),
        Some(&rows),
    )
    .unwrap()
    .unwrap();
    assert_eq!(result.blocked_arrival_rowid, Some(5));
    assert_eq!(result.history_highwater, 7);
    assert_eq!(
        result.selected.iter().map(|r| r.rowid).collect::<Vec<_>>(),
        vec![1, 2, 4, 3]
    );
}
#[test]
fn cached_conflict_unresolved_foreign_and_policy_refusal() {
    let rows = [
        row(1, 1.0, false),
        row(2, 2.0, false),
        row(3, 5.0, false),
        row(4, 6.0, false),
    ];
    let cached = ObservedCache::Present {
        through_rowid: 4,
        summarized_count: 4,
        nested_canonical_id: Some("chat"),
    };
    assert!(summary_work_metadata(
        &owner(),
        &chat(),
        request(),
        observation(cached),
        Some(&rows)
    )
    .unwrap()
    .is_none());
    let mut o = observation(ObservedCache::Absent);
    o.account_ai_disabled = Some(true);
    assert!(summary_work_metadata(&owner(), &chat(), request(), o, None)
        .unwrap()
        .is_none());
    o.account_ai_disabled = Some(false);
    o.owner = "other";
    assert!(matches!(
        summary_work_metadata(&owner(), &chat(), request(), o, Some(&rows)),
        Err(SummaryWorkError::IncoherentObservation)
    ));
}
#[test]
fn takes_arrival_limit_before_time_sort() {
    let ids: Vec<_> = (1..=101).map(|id| id.to_string()).collect();
    let rows: Vec<_> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| MessageAnchorMetadata {
            owner: "fictional-owner",
            conversation_id: "chat",
            source: "local",
            message_id: id,
            rowid: (i + 1) as i64,
            received_at: (101 - i) as f64,
            deleted_at: None,
        })
        .collect();
    let result = summary_work_metadata(
        &owner(),
        &chat(),
        AnchorRequest {
            message_id: "",
            source: "",
            rowid: None,
        },
        observation(ObservedCache::Absent),
        Some(&rows),
    )
    .unwrap()
    .unwrap();
    assert_eq!(result.selected.len(), 100);
    assert_eq!(result.selected[0].rowid, 100);
    assert_eq!(result.selected[99].rowid, 1);
    assert_eq!(result.history_highwater, 101);
}
