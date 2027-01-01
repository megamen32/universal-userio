use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn order(input: Value) -> Value {
    execute_pure(&json!({"version":1,"request_id":"fixture",
        "operation":"telemost.order_metadata_times","input":input}))
}

#[test]
fn actual_pure_runtime_command_orders_only_timestamp_indices() {
    assert_eq!(
        order(json!({"started_at":[0.0,5,5,-0.0,-1]})),
        json!({"version":1,"request_id":"fixture","ok":true,
                "result":{"indices":[1,2,0,3,4]}})
    );
    let times: Vec<_> = (0..65).collect();
    let expected: Vec<_> = (15..65).rev().collect();
    assert_eq!(order(json!({"started_at":times}))["result"]["indices"],json!(expected));
    assert_eq!(order(json!({"started_at":[]}))["result"]["indices"],json!([]));
}

#[test]
fn malformed_command_never_returns_indices() {
    for input in [
        json!({"started_at":[true]}),
        json!({"started_at":["1"]}),
        json!({"started_at":[9007199254740992_u64]}),
        json!({"started_at":[null]}),
        json!({"started_at":[1],"owner":"outside"}),
    ] {
        assert_eq!(
            order(input),
            json!({"version":1,"request_id":"fixture","ok":false,
                   "error":{"code":"invalid_request"}})
        );
    }
}
