use serde_json::{json, Value};
use userio_core::command::execute_pure;

#[test]
fn exact_python_whitespace_and_display_defaults() {
    let rows: Vec<Value> = serde_json::from_str(include_str!("fixtures/mail_display_v1.json")).unwrap();
    for row in rows {
        let result = execute_pure(&json!({"version":1,"request_id":row["id"],"operation":"mail.present_body",
            "input":{"identity":row["identity"],"subject":row["subject"],"body":row["body"]}}));
        assert_eq!(result,json!({"version":1,"request_id":row["id"],"ok":true,"result":{"text":row["expected"]}}));
    }
}

#[test]
fn rejects_non_display_inputs() {
    for input in [json!({"identity":"fixture","subject":"subject"}),
        json!({"identity":"fixture","subject":"subject","body":null}),
        json!({"identity":"fixture","subject":"subject","body":"body","provider":"fictional"})] {
        assert_eq!(execute_pure(&json!({"version":1,"request_id":"fixture","operation":"mail.present_body","input":input})),
                   json!({"version":1,"request_id":"fixture","ok":false,"error":{"code":"invalid_request"}}));
    }
}
