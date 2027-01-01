use serde_json::{json, Value};
use userio_core::command::execute_pure;

#[test]
fn native_delivery_presentation_preserves_frozen_receipts() {
    let rows: Value = serde_json::from_str(include_str!("fixtures/delivery_fields_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let req = json!({"version":1,"request_id":row["id"],"operation":"delivery.present_receipt",
            "input":{"receipt":row["receipt"]}});
        assert_eq!(execute_pure(&req), json!({"version":1,"request_id":row["id"],"ok":true,
            "result":row["expected"]}), "{}", row["id"]);
    }
}

#[test]
fn presentation_requires_exact_typed_input() {
    for input in [json!({"receipt":true}), json!({"receipt":"x","confirm":true}), json!({})] {
        let req = json!({"version":1,"request_id":"invalid","operation":"delivery.present_receipt","input":input});
        assert_eq!(execute_pure(&req), json!({"version":1,"request_id":"invalid","ok":false,
            "error":{"code":"invalid_request"}}));
    }
}
