use serde_json::{json, Value};
use userio_core::command::execute_pure;

#[test]
fn capability_projection_preserves_only_exact_declared_strings() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/connector_capability_v1.json")).unwrap();
    for (index, case) in fixture["cases"].as_array().unwrap().iter().enumerate() {
        let request = json!({"version":1,"request_id":format!("capability-{index}"),
            "operation":"connector.normalize_capabilities","input":{"capabilities":case["input"]}});
        let response = execute_pure(&request);
        assert_eq!(response["request_id"],request["request_id"],"{}",case["name"]);
        assert_eq!(response["ok"],true,"{}",case["name"]);
        assert_eq!(response["result"],case["expected"],"{}",case["name"]);
    }
}

#[test]
fn malformed_command_does_not_return_capabilities() {
    let request=json!({"version":1,"request_id":"fixture-invalid",
        "operation":"connector.normalize_capabilities",
        "input":{"capabilities":["reply"],"extra":["download"]}});
    let response=execute_pure(&request);
    assert_eq!(response["ok"],false);
    assert_eq!(response["error"]["code"],"invalid_request");
}
