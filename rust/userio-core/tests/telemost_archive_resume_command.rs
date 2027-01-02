use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn plan(input: Value) -> Value {
    execute_pure(&json!({"version":1,"request_id":"fixture",
        "operation":"telemost.plan_archive_resume","input":input}))
}

#[test]
fn command_projects_only_whole_frames_from_verified_byte_cursor() {
    for (cursor, frames, expected) in [(0, 32000, 0), (32000, 32000, 16000), (64000, 32000, 32000)]
    {
        assert_eq!(
            plan(json!({"pending_offset":cursor,"total_frames":frames})),
            json!({"version":1,"request_id":"fixture","ok":true,"result":{"start_frame":expected}})
        );
    }
}

#[test]
fn malformed_or_outside_cursor_never_returns_a_seek() {
    for input in [
        json!({"pending_offset":-1,"total_frames":32000}),
        json!({"pending_offset":1,"total_frames":32000}),
        json!({"pending_offset":64002,"total_frames":32000}),
        json!({"pending_offset":true,"total_frames":32000}),
        json!({"pending_offset":"2","total_frames":32000}),
        json!({"pending_offset":0,"total_frames":-1}),
        json!({"pending_offset":0,"total_frames":u64::MAX}),
        json!({"pending_offset":0,"total_frames":32000,"recording":"outside"}),
    ] {
        assert_eq!(
            plan(input),
            json!({"version":1,"request_id":"fixture","ok":false,
                                    "error":{"code":"invalid_request"}})
        );
    }
}
