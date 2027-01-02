use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn plan(previous: Value, current: Value) -> Value {
    execute_pure(&json!({"version":1,"request_id":"fixture",
        "operation":"telemost.plan_watch_tracks","input":{"previous":previous,"current":current}}))
}

fn track(index: u64) -> Value {
    json!({"index":index,"filename":format!("track-{index}.wav")})
}

#[test]
fn command_matches_existing_tracks_and_keeps_new_track_unbound() {
    assert_eq!(
        plan(
            json!([track(2), track(1)]),
            json!([track(1), track(3), track(2)])
        ),
        json!({"version":1,"request_id":"fixture","ok":true,"result":{"previous_indices":[1,null,0]}})
    );
    assert_eq!(
        plan(json!([]), json!([track(1)]))["result"]["previous_indices"],
        json!([null])
    );
}

#[test]
fn malformed_or_disappearing_track_never_returns_a_plan() {
    for (old, new) in [
        (json!([track(1)]), json!([])),
        (json!([track(1), track(1)]), json!([track(1)])),
        (json!([]), json!([track(1), track(1)])),
        (
            json!([track(1)]),
            json!([{"index":1,"filename":"different.wav"}]),
        ),
        (json!([]), json!([track(0)])),
        (json!([]), json!([track(9)])),
        (json!([]), json!([{"index":true,"filename":"track-1.wav"}])),
        (
            json!([]),
            json!([{"index":1,"filename":"track-1.wav","transcripts":[]}]),
        ),
    ] {
        assert_eq!(
            plan(old, new),
            json!({"version":1,"request_id":"fixture","ok":false,
                                      "error":{"code":"invalid_request"}})
        );
    }
}
