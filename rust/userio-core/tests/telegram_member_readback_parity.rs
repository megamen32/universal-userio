use serde_json::{json, Value};
use userio_core::command::execute_pure;

#[test]
fn telegram_member_readback_reference_and_command_parity() {
    let rows: Value = serde_json::from_str(include_str!("fixtures/telegram_member_readback_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let request_id = row["id"].as_str().unwrap();
        let request = json!({"version":1,"request_id":request_id,
            "operation":"telegram_member.validate_readback","input":row["input"]});
        assert_eq!(execute_pure(&request),json!({"version":1,"request_id":request_id,
            "ok":true,"result":{"valid":row["valid"]}}), "fixture {request_id}");
    }
    let malformed = json!({"version":1,"request_id":"malformed","operation":"telegram_member.validate_readback","input":{}});
    assert_eq!(execute_pure(&malformed)["error"]["code"], "invalid_request");
}
