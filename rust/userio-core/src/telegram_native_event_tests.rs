use super::*;
use serde_json::{json, Value};

#[test]
fn exact_legacy_event_structure_reference() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../tests/fixtures/telegram_native_event.json")).unwrap();
    for case in cases {
        let got = match decode(&case["payload"]) {
            Err(error) => json!({"error":match error {
                EventError::NotEventFrame => "not_event",
                EventError::ScopeShapeDenied => "scope",
                EventError::MalformedEvent => "malformed",
                EventError::UnsupportedEvent => "unsupported",
            }}),
            Ok(event) => {
                let kind = match event.kind {
                    EventShape::OutboxRead { peer_id, max_id } => json!({
                        "kind":"outbox_read","peer_id":peer_id,"max_id":max_id
                    }),
                    EventShape::GapDetected => json!({"kind":"gap"}),
                    EventShape::NewMessage {
                        outgoing,
                        peer_id,
                        id,
                        body,
                        raw_date,
                        sender_id,
                        reply_to_msg_id,
                        outgoing_origin_claim,
                    } => json!({
                            "kind":"new_message","outgoing":outgoing,"peer_id":peer_id,"id":id,
                            "body":body,"raw_date":raw_date,"sender_id":sender_id,
                            "reply_to_msg_id":reply_to_msg_id,"origin_present":outgoing_origin_claim.is_some(),
                            "outgoing_origin_claim":outgoing_origin_claim
                    }),
                };
                json!({"account":event.claimed_account,"route":event.claimed_route,
                    "cursor":event.cursor,"event":kind})
            }
        };
        assert_eq!(got, case["expected"], "{case}");
    }
}
