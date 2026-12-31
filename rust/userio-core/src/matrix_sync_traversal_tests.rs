use super::*;
use serde_json::Value;

#[test]
fn exact_legacy_matrix_outer_sync_room_order() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../tests/fixtures/matrix_sync_traversal.json")).unwrap();
    for case in cases {
        let rooms: Vec<_> = case["rooms"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| RoomSlot {
                membership: if r["listed"].as_bool().unwrap() {
                    Membership::Listed
                } else {
                    Membership::Unlisted
                },
                shape: match r["shape"].as_str().unwrap() {
                    "nonobject" => RoomShape::NonObject,
                    "invalid" => RoomShape::InvalidTimeline,
                    "limited" => RoomShape::Timeline {
                        limited_exact_true: true,
                    },
                    _ => RoomShape::Timeline {
                        limited_exact_true: false,
                    },
                },
            })
            .collect();
        let cursor = match case["cursor"].as_str() {
            None => CursorPresence::Missing,
            Some("") => CursorPresence::Empty,
            Some(_) => CursorPresence::Nonempty,
        };
        let start = SyncTraversal::begin(
            case["next_batch_valid"].as_bool().unwrap(),
            case["join_valid"]
                .as_bool()
                .unwrap()
                .then_some(rooms.as_slice()),
            cursor,
            case["wildcard"].as_bool().unwrap(),
            case["limit"].as_u64().unwrap() as usize,
        );
        let mut steps = Vec::new();
        let error = match start {
            Err(TraversalError::InvalidSync) => "sync",
            Err(e) => panic!("unexpected {e:?}"),
            Ok(mut traversal) => loop {
                let step = match traversal.next_room() {
                    Ok(Some(step)) => step,
                    Ok(None) => break "",
                    Err(TraversalError::InvalidTimeline) => break "timeline",
                    Err(e) => panic!("unexpected {e:?}"),
                };
                steps.push(serde_json::json!([
                    step.slot,
                    step.gap_needed,
                    step.remaining_limit
                ]));
                let consumed = case["rooms"][step.slot]["consumed"].as_u64().unwrap() as usize;
                match traversal.record_projected(step, consumed) {
                    Ok(()) => (),
                    Err(TraversalError::BatchLimit) => break "limit",
                    Err(e) => panic!("unexpected {e:?}"),
                }
            },
        };
        assert_eq!(serde_json::json!(steps), case["steps"], "{case}");
        assert_eq!(error, case["error"].as_str().unwrap(), "{case}");
    }
}

#[test]
fn unfinished_or_mismatched_room_cannot_skip_shared_consumption() {
    let rooms = [RoomSlot {
        membership: Membership::Listed,
        shape: RoomShape::Timeline {
            limited_exact_true: true,
        },
    }; 2];
    let begin =
        || SyncTraversal::begin(true, Some(&rooms), CursorPresence::Nonempty, false, 1).unwrap();
    let mut traversal = begin();
    let step = traversal.next_room().unwrap().unwrap();
    assert_eq!(traversal.next_room(), Err(TraversalError::UnfinishedRoom));
    assert_eq!(
        traversal.record_projected(step, 0),
        Err(TraversalError::Failed)
    );
    let mut traversal = begin();
    let step = traversal.next_room().unwrap().unwrap();
    assert_eq!(
        traversal.record_projected(RoomStep { slot: 1, ..step }, 0),
        Err(TraversalError::WrongRoom)
    );
    let mut traversal = begin();
    let step = traversal.next_room().unwrap().unwrap();
    assert_eq!(
        traversal.record_projected(step, 2),
        Err(TraversalError::BatchLimit)
    );
    assert_eq!(traversal.next_room(), Err(TraversalError::Failed));
}
