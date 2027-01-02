//! Already captured WhatsApp fixture history; no bridge or live queue.
use serde_json::Value;
use userio_read_store::whatsapp_captured_read::{recent, WhatsAppProjectionError};

#[test]
fn captured_recent_preserves_legacy_refs_order_duplicates_and_limits() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/whatsapp_captured_history_v1.json")).unwrap();
    for row in fixture["cases"].as_array().unwrap() {
        let got = recent(&row["captured"], row["chat"].as_str().unwrap(), row["limit"].as_i64()).unwrap();
        assert_eq!(got, row["expected"].as_array().unwrap().clone());
    }
}

#[test]
fn malformed_capture_never_returns_partial_history() {
    let fixture: Value = serde_json::from_str(include_str!("fixtures/whatsapp_captured_history_v1.json")).unwrap();
    for row in fixture["refusals"].as_array().unwrap() {
        let error = match row["error"].as_str().unwrap() {
            "MalformedDrain" => WhatsAppProjectionError::MalformedDrain,
            "MalformedMessage" => WhatsAppProjectionError::MalformedMessage,
            "UnsupportedProviderValue" => WhatsAppProjectionError::UnsupportedProviderValue,
            _ => panic!("unknown fixture error"),
        };
        assert_eq!(recent(&row["captured"], "fiction-room", None), Err(error));
    }
}

#[test]
fn captured_list_and_one_match_actual_legacy_inbox_selectors() {
    use userio_read_store::whatsapp_captured_read::{list, one};
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/whatsapp_captured_selectors_v1.json")).unwrap();
    let captured = &fixture["captured"];
    let unchanged = captured.clone();
    assert_eq!(
        list(captured).unwrap(),
        fixture["expected_list"].as_array().unwrap().clone()
    );
    for row in fixture["one_cases"].as_array().unwrap() {
        let selected = one(
            captured,
            row["chat"].as_str().unwrap(),
            row["id"].as_u64().unwrap(),
        )
        .unwrap();
        assert_eq!(selected.unwrap_or(Value::Null), row["expected"]);
    }
    assert_eq!(
        *captured, unchanged,
        "a read-only snapshot never drains or mutates"
    );
    assert!(list(&serde_json::json!([])).unwrap().is_empty());
    assert_eq!(
        one(&serde_json::json!([]), "fixture-alpha", 1).unwrap(),
        None
    );
}

#[test]
fn captured_list_and_one_refuse_malformed_batches_before_partial_results() {
    use userio_read_store::whatsapp_captured_read::{list, one};
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/whatsapp_captured_history_v1.json")).unwrap();
    for row in fixture["refusals"].as_array().unwrap() {
        let expected = match row["error"].as_str().unwrap() {
            "MalformedDrain" => WhatsAppProjectionError::MalformedDrain,
            "MalformedMessage" => WhatsAppProjectionError::MalformedMessage,
            "UnsupportedProviderValue" => WhatsAppProjectionError::UnsupportedProviderValue,
            _ => panic!("unknown fixture error"),
        };
        assert_eq!(list(&row["captured"]), Err(expected));
        assert_eq!(one(&row["captured"], "fixture-alpha", 1), Err(expected));
    }
}
