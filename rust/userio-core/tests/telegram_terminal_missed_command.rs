use serde_json::{json, Value};
use userio_core::command::execute_pure;

fn valid(record: Value) -> bool {
    let result = execute_pure(&json!({
        "version":1,"request_id":"terminal-fixture",
        "operation":"telegram.validate_terminal_missed",
        "input":{"identity":"fixture-uuid","record":record}
    }));
    assert_eq!(result["ok"], true);
    result["result"]["valid"].as_bool().unwrap()
}

fn record() -> Value {
    json!({
        "call_id":"fixture-uuid","admission_id":"fixture-uuid",
        "owner_user_id":"owner","request_id":"request-fixture",
        "account_ref":"telegram:100","target":"200",
        "store_generation":"abcdef0123456789abcdef0123456789",
        "status":"unanswered","answered":false,"relay_status":"CLOSED",
        "relay_reconciliation":null,"provider_call_id":"11",
        "relay_discard_request_id":"rpc-00000002",
        "relay_terminal_missed":{
            "receipt_type":"telegram-relay-discard-fenced-v1","admission_id":"fixture-uuid",
            "account_id":"telegram:100","recipient_id":"200","call_id":"11",
            "request_id":"rpc-00000002","discarded":true,"owner_user_id":"owner",
            "noticeplace_request_id":"request-fixture",
            "store_generation":"abcdef0123456789abcdef0123456789"
        }
    })
}

#[test]
fn exact_terminal_missed_receipt_only() {
    assert!(valid(record()));
    for (field, value) in [
        ("relay_status", json!("UNKNOWN")),
        ("answered", json!(0)),
        ("status", json!("active")),
        ("relay_reconciliation", json!("pending")),
        ("call_id", json!("foreign")),
        ("store_generation", json!("ABCDEF")),
        ("provider_call_id", json!("01")),
        ("provider_call_id", json!("9223372036854775808")),
        ("relay_discard_request_id", json!("rpc-0000002")),
    ] {
        let mut bad = record();
        bad[field] = value;
        assert!(!valid(bad), "{field}");
    }
    for (field, value) in [
        ("call_id", json!("12")),
        ("discarded", json!(1)),
        ("discarded", json!(false)),
        ("account_id", json!("telegram:101")),
        ("recipient_id", json!("201")),
        ("owner_user_id", json!("other")),
        ("request_id", json!("rpc-00000003")),
        ("extra", json!(true)),
        ("store_generation", json!("another")),
    ] {
        let mut bad = record();
        bad["relay_terminal_missed"][field] = value;
        assert!(!valid(bad), "{field}");
    }
    let mut bad = record();
    bad["relay_terminal_missed"] = Value::Null;
    assert!(!valid(bad));
}

fn selected_valid(operation: &str, input: Value) -> bool {
    let result = execute_pure(&json!({
        "version":1,"request_id":"terminal-fixture",
        "operation":operation,"input":input
    }));
    assert_eq!(result["ok"], true);
    result["result"]["valid"].as_bool().unwrap()
}

#[test]
fn request_call_peer_and_discard_ack_are_exact() {
    let peer = json!({"type":"phoneCallWaiting","admin_id":"100","participant_id":"200",
                      "id":"11","access_hash":"-9223372036854775808"});
    let input = |receipt: Value| json!({"caller":"100","target":"200","receipt":receipt});
    assert!(selected_valid(
        "telegram.validate_call_peer",
        input(peer.clone())
    ));
    for (field, value) in [
        ("type", json!("phoneCallDiscarded")),
        ("admin_id", json!("101")),
        ("participant_id", json!("201")),
        ("id", json!("0")),
        ("id", json!(11)),
        ("access_hash", json!("9223372036854775808")),
        ("access_hash", json!("-01")),
        ("access_hash", json!("+1")),
        ("access_hash", json!("--1")),
    ] {
        let mut bad = peer.clone();
        bad[field] = value;
        assert!(
            !selected_valid("telegram.validate_call_peer", input(bad)),
            "{field}"
        );
    }
    let mut zero = peer;
    zero["access_hash"] = json!("-0");
    assert!(selected_valid("telegram.validate_call_peer", input(zero)));
    let expected = json!({"receipt_type":"telegram-relay-discard-fenced-v1",
        "admission_id":"admission","account_id":"telegram:100","recipient_id":"200",
        "call_id":"11","request_id":"rpc-00000002","discarded":true});
    let discard = |receipt: Value| json!({"expected":expected,"receipt":receipt});
    assert!(selected_valid(
        "telegram.validate_discard_receipt",
        discard(expected.clone())
    ));
    for (field, value) in [
        ("call_id", json!("12")),
        ("discarded", json!(1)),
        ("discarded", json!(false)),
        ("request_id", json!("rpc-00000003")),
        ("recipient_id", json!("201")),
        ("extra", json!(true)),
    ] {
        let mut bad = expected.clone();
        bad[field] = value;
        assert!(
            !selected_valid("telegram.validate_discard_receipt", discard(bad)),
            "{field}"
        );
    }
}
