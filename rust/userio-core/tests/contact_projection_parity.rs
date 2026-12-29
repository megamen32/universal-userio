use serde_json::{json, Value};
use userio_core::command::execute_pure;

#[test]
fn registered_contact_projection_uses_the_shared_exact_fixture() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/contact_projection_v1.json")).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    for (index, case) in cases.iter().enumerate() {
        let request = json!({
            "version": 1, "request_id": format!("contact-{index}"),
            "operation": "contact.telegram_projection",
            "input": {"account_ref": fixture["account_ref"],
                      "requested_username": fixture["requested_username"],
                      "result": case["result"]}
        });
        let response = execute_pure(&request);
        assert_eq!(response["request_id"], request["request_id"], "{}", case["name"]);
        assert_eq!(response["ok"], true, "{}", case["name"]);
        assert_eq!(response["result"], case["expected"], "{}", case["name"]);
    }
}

#[test]
fn malformed_command_input_is_not_contact_authority() {
    let request = json!({"version":1,"request_id":"contact-invalid",
        "operation":"contact.telegram_projection",
        "input":{"account_ref":"telegram:123","requested_username":"fixture_user",
                 "result":{"peer_id":"456","username":"fixture_user"},"override":true}});
    let response=execute_pure(&request);
    assert_eq!(response["ok"],false);
    assert_eq!(response["error"]["code"],"invalid_request");
}
