use serde_json::{json, Value};
use userio_core::command::execute_pure;
fn evaluate(operation: &str, input: Value) -> Value {
    let output = execute_pure(
        &json!({"version":1,"request_id":"telegram-fixture","operation":operation,"input":input}),
    );
    assert_eq!(output["ok"], true);
    output["result"].clone()
}
#[test]
fn one_dial_gate_precedes_provider_effect() {
    for (attempted, stopping, terminal, action) in [
        (false, false, false, "allow"),
        (true, false, false, "duplicate"),
        (true, true, false, "duplicate"),
        (false, true, false, "refuse"),
        (false, false, true, "refuse"),
    ] {
        assert_eq!(
            evaluate(
                "telegram.plan_worker_dial",
                json!({"attempted":attempted,"stopping":stopping,"terminal":terminal})
            ),
            json!({"action":action})
        );
    }
}
#[test]
fn terminal_state_never_regresses_and_disconnect_is_uncertain_after_dial() {
    let plan = |status, answered, kind, rpc_attempted| {
        evaluate(
            "telegram.worker_lifecycle",
            json!({"status":status,"answered":answered,"kind":kind,"rpc_attempted":rpc_attempted}),
        )
    };
    assert_eq!(
        plan("accepted", false, "prepared", false)["status"],
        "ringing"
    );
    assert_eq!(
        plan("ringing", false, "connected", true),
        json!({"action":"apply","status":"active","answered":true})
    );
    assert_eq!(plan("active", true, "prepared", true)["action"], "ignore");
    assert_eq!(plan("active", true, "ended", true)["status"], "completed");
    assert_eq!(
        plan("ringing", false, "ended", true)["status"],
        "unanswered"
    );
    assert_eq!(
        plan("completed", true, "prepared", true)["action"],
        "ignore"
    );
    assert_eq!(
        plan("unanswered", false, "connected", true)["action"],
        "ignore"
    );
    assert_eq!(plan("unknown", false, "ended", true)["action"], "ignore");
    assert_eq!(
        plan("ringing", false, "disconnect", true)["status"],
        "unknown"
    );
    assert_eq!(
        plan("ringing", false, "disconnect", false)["status"],
        "failed"
    );
    assert_eq!(
        plan("completed", true, "disconnect", true)["status"],
        "completed"
    );
}
