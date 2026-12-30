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
