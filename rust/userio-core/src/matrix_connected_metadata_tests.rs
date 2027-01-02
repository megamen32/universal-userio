use super::*;
use serde_json::{json, Value};

#[test]
fn actual_legacy_connected_matrix_metadata_reference() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/matrix_connected_metadata.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let projected = &case["message"];
        let message = Message {
            room_id: projected["room_id"].as_str().unwrap(),
            event_id: projected["event_id"].as_str().unwrap(),
            sender: projected["sender"].as_str().unwrap(),
            body: "", // independently projected; not used by metadata
            received_at: projected["received_at"].as_f64().unwrap(),
            direction: if projected["direction"] == "incoming" {
                Direction::Incoming
            } else {
                Direction::Outgoing
            },
        };
        let presence = if case["cursor_presence"] == "missing" {
            CursorPresence::Missing
        } else {
            CursorPresence::Present
        };
        let got = project_connected(
            case["source"].as_str().unwrap(),
            &message,
            presence,
            case["fallback"].as_f64(),
        )
        .unwrap();
        assert_eq!(
            json!({
                "source":got.source,"account_ref":got.account_ref,"message_id":got.local_message_id,
                "sender":got.sender,"received_at":got.received_at,"peer_id":got.peer_id,
                "direction":match got.direction{Direction::Incoming=>"incoming",Direction::Outgoing=>"outgoing"},
                "conversation_kind":got.conversation_kind,"route_id":got.route_hint,"reconciliation":got.reconciliation
            }),
            case["expected"],
            "{case}"
        );
    }
}

#[test]
fn missing_invalid_fallback_refuses_zero_but_nonzero_never_uses_fallback() {
    let mut message = Message {
        room_id: "fixture-room",
        event_id: "fixture-event",
        sender: "fixture-sender",
        body: "",
        received_at: 0.0,
        direction: Direction::Incoming,
    };
    assert_eq!(
        project_connected("matrix:fixture", &message, CursorPresence::Missing, None),
        Err(MetadataError::MissingFallback)
    );
    assert_eq!(
        project_connected(
            "matrix:fixture",
            &message,
            CursorPresence::Present,
            Some(f64::NAN)
        ),
        Err(MetadataError::InvalidTimestamp)
    );
    message.received_at = -1.25;
    assert_eq!(
        project_connected(
            "matrix:fixture",
            &message,
            CursorPresence::Present,
            Some(f64::NAN)
        )
        .unwrap()
        .received_at,
        -1.25
    );
}
