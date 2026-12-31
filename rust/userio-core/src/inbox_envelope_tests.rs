use super::*;
use crate::inbox_envelope_metadata::{ConversationKind, Direction};
use serde_json::{json, Map, Value};

fn flat(decoded: DecodedInbox<'_>) -> Value {
    let attachments: Vec<_> = decoded
        .attachments
        .into_iter()
        .map(|d| {
            let mut row = Map::new();
            row.insert("idx".to_owned(), json!(d.idx));
            for (key, value) in d.fields {
                row.insert(key.to_owned(), value.clone());
            }
            if let Some(size) = d.size_decimal {
                row.insert("size_decimal".to_owned(), json!(size));
            }
            Value::Object(row)
        })
        .collect();
    let m = decoded.metadata;
    json!({
        "source":m.source,"message_id":m.message_id,"sender":m.sender,"body":decoded.body,
        "received_at":m.received_at,"sender_name":m.sender_name,"attachments":attachments,
        "direction":match m.direction {
            Direction::Incoming => "incoming",Direction::Outgoing => "outgoing",Direction::System => "system"
        },
        "conversation_kind":match m.conversation_kind {
            ConversationKind::Unspecified => "",ConversationKind::Direct => "direct",
            ConversationKind::Group => "group",ConversationKind::Channel => "channel",
            ConversationKind::Unknown => "unknown",ConversationKind::TelegramBot => "telegram_bot"
        },
        "peer_id":m.peer_id,"reconciliation":m.reconciliation,"sender_is_bot":m.sender_is_bot,
        "edited_at":m.edited_at,"provider_read":m.provider_read,
        "conversation_title":decoded.conversation_title,"outbox_receipt":decoded.outbox_receipt,
        "provider_reply_to":decoded.provider_reply_to,"provider_thread_id":decoded.provider_thread_id,
        "peer_profile":decoded.peer_profile,
    })
}

#[test]
fn exact_full_legacy_envelope_reference() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../tests/fixtures/inbox_envelope.json")).unwrap();
    for case in cases {
        let actual = match decode(&case["payload"], case["arrival"].as_f64().unwrap()) {
            Ok(value) => flat(value),
            Err(EnvelopeError::Metadata(e)) => json!({"error":e.legacy_message()}),
            Err(e) => panic!("unsupported fixture failure {e:?}"),
        };
        assert_eq!(actual, case["expected"], "{case}");
    }
}

#[test]
fn forged_trust_claims_and_unsupported_values_never_create_authority() {
    let input = json!({"schema":"universal.inbox.message.v1","source":"telegram",
        "message_id":"fictional-id","sender":"fictional-sender",
        "trusted_event_type":"fictional-claim","approval_required":true,"provenance_verified":true});
    let result = flat(decode(&input, 100.0).unwrap());
    for key in [
        "trusted_event_type",
        "approval_required",
        "provenance_verified",
    ] {
        assert!(result.get(key).is_none());
    }
    let mut malformed = input.clone();
    malformed["attachments"] = json!([{"size":1.0e30}]);
    malformed["direction"] = json!("invalid");
    assert_eq!(
        decode(&malformed, 100.0),
        Err(EnvelopeError::Metadata(DecodeError::InvalidDirection))
    );
    malformed["direction"] = json!("incoming");
    assert_eq!(
        decode(&malformed, 100.0),
        Err(EnvelopeError::Descriptors(
            DescriptorError::UnsupportedNumericSize
        ))
    );
}
