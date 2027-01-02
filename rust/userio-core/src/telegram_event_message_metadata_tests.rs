use super::*;
use crate::telegram_native_event;
use serde_json::{json, Value};

#[test]
fn exact_legacy_event_message_metadata_reference() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/telegram_event_message_metadata.json"
    ))
    .unwrap();
    for case in cases {
        let event = telegram_native_event::decode(&case["payload"]).unwrap();
        let got = match project(&event) {
            Ok(projected) => {
                let m = projected.metadata;
                json!({"source":m.source,"message_id":m.message_id,"sender":m.sender,
                    "peer_id":m.peer_id,"received_at":m.received_at,"direction":if m.direction==Direction::Outgoing {"outgoing"}else{"incoming"},
                    "reconciliation":m.reconciliation,"provider_reply_to":projected.provider_reply_to})
            }
            Err(ProjectionError::Date(_)) => json!({"error":"date"}),
            Err(ProjectionError::EnvelopeMetadata(e)) => json!({"error":e.legacy_message()}),
            Err(ProjectionError::ScopeShapeDenied) => json!({"error":"inbound_scope_denied"}),
            Err(e) => panic!("unexpected fixture {e:?}"),
        };
        assert_eq!(got, case["expected"], "{case}");
    }
}
