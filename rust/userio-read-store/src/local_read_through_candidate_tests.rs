use super::*;

fn owner() -> AdmittedOwner<'static> {
    AdmittedOwner::from_admission("fictional-owner").unwrap()
}
fn request() -> ReadThroughRequest<'static> {
    ReadThroughRequest {
        raw_conversation_id: "old-chat",
        message_id: "fictional-key",
    }
}
fn alias() -> Option<FirstAliasObservation<'static>> {
    Some(FirstAliasObservation {
        owner: "fictional-owner",
        raw_conversation_id: "old-chat",
        resolved_conversation_id: "canonical-chat",
    })
}
fn cursor(direction: &str) -> ReadCursor {
    ReadCursor {
        rowid: 8,
        received_at: 20.0,
        direction: direction.into(),
    }
}
fn observed<'a>(cursor: &'a ReadCursor) -> Option<CursorObservation<'a>> {
    Some(CursorObservation {
        owner: "fictional-owner",
        selected_message_id: "fictional-key",
        queried_conversation_id: "canonical-chat",
        cursor: Some(cursor),
    })
}
fn row(
    rowid: i64,
    time: f64,
    direction: &str,
    deleted: bool,
    seen: bool,
    key: bool,
) -> ReadThroughRow<'_> {
    ReadThroughRow {
        owner: "fictional-owner",
        conversation_id: "canonical-chat",
        rowid,
        received_at: time,
        direction,
        deleted,
        seen,
        cursor_key_matches: key,
    }
}
fn snapshot<'a>(rows: &'a [ReadThroughRow<'a>]) -> Option<CompleteReadThroughObservation<'a>> {
    Some(CompleteReadThroughObservation {
        owner: "fictional-owner",
        conversation_id: "canonical-chat",
        complete: true,
        rows,
    })
}
#[test]
fn exact_time_rowid_tie_and_outgoing_cursor_accepted_boundary() {
    let c = cursor("outgoing");
    let rows = [
        row(9, 20.0, "incoming", false, false, false),
        row(7, 20.0, "incoming", false, false, false),
        row(8, 20.0, "outgoing", false, false, true),
        row(11, 19.0, "incoming", false, false, false),
        row(4, 17.0, "outgoing", false, false, false),
        row(3, 18.0, "incoming", true, false, false),
        row(2, 18.0, "incoming", false, true, false),
        row(1, 21.0, "incoming", false, false, false),
        row(5, 18.0, "other-retained-direction", false, false, false),
    ];
    assert_eq!(
        propose_local_read_through(
            &owner(),
            request(),
            alias(),
            observed(&c),
            snapshot(&rows),
            30.0
        )
        .unwrap(),
        LocalReadThroughCandidate {
            conversation_id: "canonical-chat",
            cursor_rowid: 8,
            cursor_received_at: 20.0,
            observed_now: 30.0,
            candidate_rowids: vec![5, 7, 11]
        }
    );
}
#[test]
fn incoming_cursor_inclusive_and_no_required_provider_read() {
    let c = cursor("incoming");
    let rows = [row(8, 20.0, "incoming", false, false, true)];
    assert_eq!(
        propose_local_read_through(
            &owner(),
            request(),
            alias(),
            observed(&c),
            snapshot(&rows),
            30.0
        )
        .unwrap()
        .candidate_rowids,
        vec![8]
    );
    let rows = [row(8, 20.0, "incoming", false, true, true)];
    assert!(propose_local_read_through(
        &owner(),
        request(),
        alias(),
        observed(&c),
        snapshot(&rows),
        30.0
    )
    .unwrap()
    .candidate_rowids
    .is_empty());
}
#[test]
fn missing_cursor_alias_chain_and_incomplete_snapshot_refused() {
    let c = cursor("incoming");
    let rows = [row(8, 20.0, "incoming", false, false, true)];
    let o = observed(&c).unwrap();
    assert_eq!(
        propose_local_read_through(
            &owner(),
            request(),
            alias(),
            Some(CursorObservation { cursor: None, ..o }),
            snapshot(&rows),
            30.0
        ),
        Err(ReadThroughFactsError::MissingCursor)
    );
    let o = observed(&c).unwrap();
    assert!(propose_local_read_through(
        &owner(),
        request(),
        alias(),
        Some(CursorObservation {
            queried_conversation_id: "second-hop",
            ..o
        }),
        snapshot(&rows),
        30.0
    )
    .is_err());
    let f = snapshot(&rows).unwrap();
    assert!(propose_local_read_through(
        &owner(),
        request(),
        alias(),
        observed(&c),
        Some(CompleteReadThroughObservation {
            complete: false,
            ..f
        }),
        30.0
    )
    .is_err());
    assert!(propose_local_read_through(
        &owner(),
        request(),
        None,
        observed(&c),
        snapshot(&rows),
        30.0
    )
    .is_err());
}
#[test]
fn foreign_duplicate_cursor_and_inconsistent_rows_refused() {
    let c = cursor("incoming");
    let correct = row(8, 20.0, "incoming", false, false, true);
    for rows in [
        vec![ReadThroughRow {
            owner: "foreign",
            ..correct
        }],
        vec![ReadThroughRow {
            conversation_id: "foreign",
            ..correct
        }],
        vec![correct, correct],
        vec![correct, row(7, 20.0, "incoming", false, false, true)],
        vec![ReadThroughRow {
            deleted: true,
            ..correct
        }],
        vec![ReadThroughRow {
            received_at: 21.0,
            ..correct
        }],
        vec![],
    ] {
        assert!(propose_local_read_through(
            &owner(),
            request(),
            alias(),
            observed(&c),
            snapshot(&rows),
            30.0
        )
        .is_err());
    }
}
