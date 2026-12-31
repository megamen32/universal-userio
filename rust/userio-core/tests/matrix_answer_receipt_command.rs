use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn valid() -> Value {
    json!({"type":"receipt","state":"answered","callId":"engine-fixture","turns":1,
        "text":"synthetic","cleanup_acknowledged":true,"local_speech_acknowledged":true})
}

fn verify(receipt: Value, engine: &str) -> Value {
    execute_pure(&json!({"version":1,"request_id":"fixture",
        "operation":"matrix.verify_answer_receipt",
        "input":{"receipt":receipt,"engine_call_id":engine}}))
}

#[test]
fn command_accepts_only_bound_speech_and_cleanup_receipt() {
    assert_eq!(
        verify(valid(), "engine-fixture")["result"],
        json!({"verified":true})
    );
    for (field, value) in [
        ("type", json!("error")),
        ("state", json!("unanswered")),
        ("callId", json!("foreign")),
        ("turns", json!(false)),
        ("turns", json!(0)),
        ("turns", json!(-1)),
        ("turns", json!(1.0)),
        ("text", json!(" \u{001f}\u{0085}")),
        ("text", json!(4)),
        ("cleanup_acknowledged", json!(1)),
        ("local_speech_acknowledged", json!(false)),
    ] {
        let mut receipt = valid();
        receipt[field] = value;
        assert_eq!(
            verify(receipt, "engine-fixture")["result"],
            json!({"verified":false}),
            "{field}"
        );
    }
    assert_eq!(
        verify(valid(), "foreign")["result"],
        json!({"verified":false})
    );
    for bad in [Value::Null, json!([]), json!("receipt"), json!({})] {
        assert_eq!(
            verify(bad, "engine-fixture")["result"],
            json!({"verified":false})
        );
    }
}

#[test]
fn command_does_not_accept_the_receipt_authority_from_outer_fields() {
    let result = execute_pure(&json!({"version":1,"request_id":"fixture",
        "operation":"matrix.verify_answer_receipt",
        "input":{"receipt":valid(),"engine_call_id":"engine-fixture","verified":true}}));
    assert_eq!(result["error"], json!({"code":"invalid_request"}));
}
