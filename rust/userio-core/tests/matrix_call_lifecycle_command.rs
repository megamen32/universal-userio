use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn plan(
    status: &str,
    answered: bool,
    kind: &str,
    bound: bool,
    routed: bool,
    received: Value,
) -> Value {
    let result = execute_pure(&json!({"version":1,"request_id":"matrix-fixture",
        "operation":"matrix.call_lifecycle","input":{"status":status,"answered":answered,
        "kind":kind,"bound":bound,"routed":routed,"received":received,"max_pcm_bytes":96000}}));
    assert_eq!(result["ok"], true);
    result["result"].clone()
}

#[test]
fn bound_monotonic_status_and_real_terminal_pcm() {
    assert_eq!(
        plan("accepted", false, "active", true, true, Value::Null),
        json!({"action":"apply","status":"active","answered":true,"received_audio_bytes":null})
    );
    for (status, kind, bound) in [
        ("active", "ringing", true),
        ("completed", "active", true),
        ("unanswered", "ringing", true),
        ("ringing", "active", false),
        ("active", "ended", false),
        ("completed", "ended", true),
    ] {
        assert_eq!(
            plan(
                status,
                status == "active" || status == "completed",
                kind,
                bound,
                true,
                json!(96000)
            )["action"],
            "ignore"
        );
    }
    assert_eq!(
        plan("active", true, "ended", true, true, json!(96000)),
        json!({"action":"apply","status":"completed","answered":true,"received_audio_bytes":96000})
    );
    for bad in [json!(true), json!(3), json!(96002), json!(-2), json!(2.0)] {
        assert_eq!(
            plan("active", true, "ended", true, true, bad)["received_audio_bytes"],
            Value::Null
        );
    }
    assert_eq!(
        plan("ringing", false, "ended", true, false, json!(20))["status"],
        "unanswered"
    );
    assert_eq!(
        plan("active", true, "disconnect", false, false, Value::Null)["status"],
        "unknown"
    );
    assert_eq!(
        plan("completed", true, "disconnect", false, false, Value::Null)["status"],
        "completed"
    );
}
