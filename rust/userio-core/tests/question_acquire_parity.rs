use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn call(input: Value) -> Value {
    execute_pure(&json!({
        "version":1, "request_id":"question-acquire-fixture",
        "operation":"question.acquire_blocker", "input":input
    }))
}

#[test]
fn exact_blocker_priority_and_presence_matrix() {
    for state in [None, Some("active"), Some("completed"), Some("paused"), Some("handoff"), Some("transferring"), Some("legacy")] {
        for delivery in [None, Some("none"), Some("in_flight"), Some("unknown"), Some("sent"), Some("failed"), Some("legacy")] {
            for has_receipt in [false,true] {
                for has_result in [false,true] {
                    let input = json!({"state":state,"delivery_state":delivery,"has_receipt":has_receipt,"has_result":has_result});
                    let expected = if ["completed","paused","handoff","transferring"].contains(&state.unwrap_or("")) {
                        Some("question_unavailable")
                    } else if ["in_flight","unknown"].contains(&delivery.unwrap_or("")) {
                        Some("delivery_receipt_must_be_reconciled")
                    } else if ["sent","failed"].contains(&delivery.unwrap_or("")) && (!has_receipt || !has_result) {
                        Some("terminal_delivery_receipt_incomplete")
                    } else {
                        None
                    };
                    assert_eq!(call(input),json!({"version":1,"request_id":"question-acquire-fixture","ok":true,"result":{"blocker":expected}}));
                }
            }
        }
    }
}

#[test]
fn rejects_malformed_envelopes_instead_of_treating_them_as_available() {
    for input in [
        json!({"state":"active","delivery_state":"none","has_receipt":0,"has_result":false}),
        json!({"state":true,"delivery_state":"none","has_receipt":false,"has_result":false}),
        json!({"state":"active","delivery_state":"none","has_receipt":false}),
        json!({"state":"active","delivery_state":"none","has_receipt":false,"has_result":false,"identity":"fixture"}),
    ] {
        assert_eq!(call(input),json!({"version":1,"request_id":"question-acquire-fixture","ok":false,"error":{"code":"invalid_request"}}));
    }
}

#[test]
fn completion_shares_terminal_receipt_requirement_with_acquisition() {
    for delivery in [None, Some("none"), Some("in_flight"), Some("unknown"), Some("sent"), Some("failed"), Some("legacy")] {
        for has_receipt in [false,true] {
            for has_result in [false,true] {
                let ready = ["sent","failed"].contains(&delivery.unwrap_or("")) && has_receipt && has_result;
                let reply = execute_pure(&json!({
                    "version":1, "request_id":"question-completion-fixture",
                    "operation":"question.complete_ready",
                    "input":{"delivery_state":delivery,"has_receipt":has_receipt,"has_result":has_result}
                }));
                assert_eq!(reply,json!({"version":1,"request_id":"question-completion-fixture","ok":true,"result":{"ready":ready}}));
                if delivery == Some("sent") || delivery == Some("failed") {
                    let acquisition = call(json!({"state":"active","delivery_state":delivery,"has_receipt":has_receipt,"has_result":has_result}));
                    assert_eq!(acquisition["result"]["blocker"].is_null(),ready);
                }
            }
        }
    }
}

#[test]
fn completion_rejects_malformed_shape() {
    for input in [
        json!({"delivery_state":"sent","has_receipt":true,"has_result":1}),
        json!({"delivery_state":true,"has_receipt":true,"has_result":true}),
        json!({"delivery_state":"sent","has_receipt":true}),
        json!({"delivery_state":"sent","has_receipt":true,"has_result":true,"receipt_ref":"fixture"}),
    ] {
        let reply = execute_pure(&json!({
            "version":1, "request_id":"question-completion-fixture",
            "operation":"question.complete_ready", "input":input
        }));
        assert_eq!(reply,json!({"version":1,"request_id":"question-completion-fixture","ok":false,"error":{"code":"invalid_request"}}));
    }
}
