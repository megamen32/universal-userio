//! Standalone focused tests; no Cargo build, network or provider effects.
#[path = "../src/matrix_adapter_core.rs"]
mod matrix;
use matrix::*;

const SELF: &str = "@self:fixture";
const PEER: &str = "@peer:fixture";

fn text<'a>(id: Option<&'a str>, sender: Option<&'a str>, body: &'a str) -> Event<'a> {
    Event {
        event_id: id,
        sender,
        timestamp: Timestamp::Milliseconds(1500.0),
        kind: EventKind::RoomMessage(MessageBody::Text(Some(body))),
    }
}

fn edit(
    id: &'static str,
    original: Option<&'static str>,
    body: Option<&'static str>,
) -> Event<'static> {
    Event {
        event_id: Some(id),
        sender: Some(PEER),
        timestamp: Timestamp::Missing,
        kind: EventKind::RoomMessage(MessageBody::Replacement { original, body }),
    }
}

#[test]
fn text_edits_duplicate_events_and_empty_text_match_reader_order() {
    let events = [
        text(Some("$original"), Some(PEER), "hello"),
        edit("$change", Some("$original"), Some("updated")),
        edit("$change", Some("$original"), Some("ignored duplicate")),
        edit("$bad", Some("$original"), Some("")),
        edit("$missing", None, Some("ignored")),
        text(Some("$self"), Some(SELF), "own"),
        text(Some("$empty"), Some(PEER), ""),
    ];
    let rooms = [RoomTimeline {
        room_id: "!one",
        events: &events,
    }];
    let result = project_poll("c2", false, &rooms, SELF, false, 100).unwrap();
    assert_eq!(result.next_batch, "c2");
    assert_eq!(result.duplicate_events, 1);
    assert_eq!(
        result
            .messages
            .iter()
            .map(|m| (m.event_id, m.body, m.received_at))
            .collect::<Vec<_>>(),
        [
            ("$original", "hello", 1.5),
            ("$original", "updated", 0.0),
            ("$empty", "", 1.5)
        ]
    );
    assert!(result
        .messages
        .iter()
        .all(|m| m.direction == Direction::Incoming));
}

#[test]
fn first_sync_observes_cursor_without_messages_or_malformed_timestamp() {
    let events = [Event {
        timestamp: Timestamp::Invalid,
        ..text(Some("$one"), Some(PEER), "not initial history")
    }];
    let rooms = [RoomTimeline {
        room_id: "!one",
        events: &events,
    }];
    assert_eq!(
        project_poll("", true, &rooms, SELF, true, 0).unwrap(),
        PollProjection {
            messages: vec![],
            next_batch: "",
            consumed: 0,
            duplicate_events: 0,
        }
    );
    assert_eq!(
        project_poll("next", false, &rooms, SELF, true, 10),
        Err(ProjectionError::InvalidTimestamp)
    );
}

#[test]
fn own_projection_direction_and_dedup_before_skipped_kind_per_room() {
    let ignored = Event {
        kind: EventKind::Other,
        ..text(Some("$dup"), Some(PEER), "ignored")
    };
    let first = [
        ignored,
        text(Some("$dup"), Some(PEER), "same ID ignored"),
        text(Some("$mine"), Some(SELF), "own"),
    ];
    let second = [text(Some("$dup"), Some(PEER), "other room")];
    let rooms = [
        RoomTimeline {
            room_id: "!one",
            events: &first,
        },
        RoomTimeline {
            room_id: "!two",
            events: &second,
        },
    ];
    let result = project_poll("n", false, &rooms, SELF, true, 2).unwrap();
    assert_eq!(result.duplicate_events, 1);
    assert_eq!(
        result
            .messages
            .iter()
            .map(|m| (m.room_id, m.event_id, m.direction))
            .collect::<Vec<_>>(),
        [
            ("!one", "$mine", Direction::Outgoing),
            ("!two", "$dup", Direction::Incoming)
        ]
    );
}

#[test]
fn missing_identity_counts_before_final_filter_and_limit_is_global() {
    let first = [
        text(None, Some(PEER), "missing id"),
        text(Some("$one"), None, "missing sender"),
    ];
    let second = [text(Some("$ok"), Some(PEER), "ordinary")];
    let rooms = [
        RoomTimeline {
            room_id: "!one",
            events: &first,
        },
        RoomTimeline {
            room_id: "!two",
            events: &second,
        },
    ];
    assert_eq!(
        project_poll("n", false, &rooms, SELF, false, 2),
        Err(ProjectionError::BatchLimit)
    );
    assert_eq!(
        project_poll("n", false, &rooms, SELF, false, 3)
            .unwrap()
            .messages[0]
            .event_id,
        "$ok"
    );
    let empty = [RoomTimeline {
        room_id: "!one",
        events: &first,
    }];
    assert!(project_poll("n", false, &empty, SELF, false, 2)
        .unwrap()
        .messages
        .is_empty());
}

#[test]
fn gap_mock_transport_preserves_opaque_stop_and_order_across_empty_page() {
    let mut gap = Gap::begin(Some("p3"), "c1", 100).unwrap();
    let mut calls = 0;
    for (from, page) in [
        (
            "p3",
            GapPage {
                chunk: vec![2],
                end: Some("p2"),
            },
        ),
        (
            "p2",
            GapPage {
                chunk: vec![],
                end: Some("p1"),
            },
        ),
        (
            "p1",
            GapPage {
                chunk: vec![1],
                end: Some("c1"),
            },
        ),
    ] {
        assert_eq!(
            gap.request(&mut calls, true).unwrap(),
            Some(GapRequest {
                from,
                to: "c1",
                limit: 100,
                direction: "b",
                filter_event_type: "m.room.message"
            })
        );
        gap.accept(page).unwrap();
    }
    assert_eq!(gap.request(&mut calls, true), Ok(None));
    assert_eq!(calls, 3);
    assert_eq!(gap.finish(), Ok(vec![1, 2]));
}

#[test]
fn gap_provider_terminal_and_zero_budget_preserve_request_limit_rules() {
    let mut gap = Gap::begin(Some("p"), "c", 500).unwrap();
    let mut calls = 0;
    assert_eq!(gap.request(&mut calls, true).unwrap().unwrap().limit, 100);
    gap.accept(GapPage {
        chunk: vec![3, 2, 1],
        end: None,
    })
    .unwrap();
    assert_eq!(gap.finish(), Ok(vec![1, 2, 3]));
    let mut zero = Gap::begin(Some("p"), "c", 0).unwrap();
    assert_eq!(zero.request(&mut calls, true).unwrap().unwrap().limit, 1);
    assert_eq!(
        zero.accept(GapPage {
            chunk: vec![1],
            end: None
        }),
        Err(GapError::HistoryBatchLimit)
    );
    assert!(zero.finish().is_err());
}

#[test]
fn gap_refuses_loop_budget_and_premature_finish_without_partial_output() {
    assert!(matches!(
        Gap::<()>::begin(None, "c", 5),
        Err(GapError::MissingStart)
    ));
    assert!(matches!(
        Gap::<()>::begin(Some(""), "c", 5),
        Err(GapError::MissingStart)
    ));
    let mut repeat = Gap::begin(Some("p"), "c", 5).unwrap();
    let mut calls = 0;
    repeat.request(&mut calls, true).unwrap();
    repeat
        .accept(GapPage {
            chunk: vec![1],
            end: Some("p"),
        })
        .unwrap();
    assert_eq!(
        repeat.request(&mut calls, true),
        Err(GapError::CatchUpBudget)
    );
    assert!(repeat.finish().is_err());
    let mut exhausted = Gap::<()>::begin(Some("p"), "c", 5).unwrap();
    let mut total_calls = 64;
    assert_eq!(
        exhausted.request(&mut total_calls, true),
        Err(GapError::CatchUpBudget)
    );
    assert_eq!(total_calls, 64);
    let mut deadline = Gap::<()>::begin(Some("p"), "c", 5).unwrap();
    assert_eq!(
        deadline.request(&mut calls, false),
        Err(GapError::CatchUpBudget)
    );
    assert!(Gap::<()>::begin(Some("p"), "c", 5)
        .unwrap()
        .finish()
        .is_err());
}
