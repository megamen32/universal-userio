use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn decide(input: Value) -> Value {
    execute_pure(&json!({"version":1,"request_id":"fixture",
        "operation":"telemost.plan_stop_receipt","input":input}))
}

#[test]
fn command_preserves_explicit_readback_and_legacy_ack() {
    for (ack, marker, status, expected) in [
        (false, "requested", "recording", "verified"),
        (false, "not_requested", "recorded", "verified"),
        (true, "missing", "recording", "legacy_ack"),
        (false, "not_requested", "recording", "retry"),
        (false, "not_requested", "unknown", "unverified"),
    ] {
        assert_eq!(
            decide(json!({"acknowledged":ack,"marker":marker,"status":status})),
            json!({"version":1,"request_id":"fixture","ok":true,"result":{"decision":expected}})
        );
    }
}

#[test]
fn malformed_receipts_cannot_return_a_stop_plan() {
    for input in [
        json!({"acknowledged":1,"marker":"missing","status":"accepted"}),
        json!({"acknowledged":true,"marker":"outside","status":"accepted"}),
        json!({"acknowledged":false,"marker":"requested","status":"outside"}),
        json!({"acknowledged":false,"marker":null,"status":"recording"}),
        json!({"acknowledged":true,"marker":"missing","status":"accepted","owner":"outside"}),
    ] {
        assert_eq!(
            decide(input),
            json!({"version":1,"request_id":"fixture","ok":false,
                                      "error":{"code":"invalid_request"}})
        );
    }
}
