use super::*;
use serde_json::{json, Value};

#[test]
fn exact_legacy_inbox_metadata_reference() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/inbox_envelope_metadata.json"
    ))
    .unwrap();
    for case in cases {
        let input = &case["payload"];
        let arrival = case["arrival"].as_f64().unwrap();
        let actual = match decode(input, arrival) {
            Err(error) => json!({"error": error.legacy_message()}),
            Ok(m) => json!({
                "source":m.source, "message_id":m.message_id, "sender":m.sender,
                "sender_name":m.sender_name,"received_at":m.received_at,
                "timestamp_origin":match m.timestamp_origin {
                    TimestampOrigin::ArrivalFallback => "fallback", TimestampOrigin::Supplied => "supplied"
                },
                "provider_read":m.provider_read,
                "direction":match m.direction {
                    Direction::Incoming => "incoming",Direction::Outgoing => "outgoing",Direction::System => "system"
                },
                "conversation_kind":match m.conversation_kind {
                    ConversationKind::Unspecified => "", ConversationKind::Direct => "direct",
                    ConversationKind::Group => "group", ConversationKind::Channel => "channel",
                    ConversationKind::Unknown => "unknown",ConversationKind::TelegramBot => "telegram_bot"
                },
                "peer_id":m.peer_id,"reconciliation":m.reconciliation,"sender_is_bot":m.sender_is_bot,
                "edited_at":m.edited_at,
            }),
        };
        assert_eq!(actual, case["expected"], "{case}");
    }
}

#[test]
fn unsupported_references_and_no_finite_arrival_fail_closed() {
    let ordinary = json!({"schema":"universal.inbox.message.v1","source":"telegram",
        "message_id":"fictional-id","sender":"fictional-sender"});
    assert_eq!(
        decode(&ordinary, f64::NAN),
        Err(DecodeError::InvalidReceivedAt)
    );
    for v in [json!({"x":1}), json!([1]), json!(1.25)] {
        let mut input = ordinary.clone();
        input["message_id"] = v;
        assert_eq!(
            decode(&input, 100.0),
            Err(DecodeError::UnsupportedMetadataValue)
        );
    }
}
