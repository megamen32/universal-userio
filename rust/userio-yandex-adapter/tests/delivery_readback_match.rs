// Lightweight test of the actual pure matcher used by the adapter. No transport.
#[path = "../src/delivery_readback_match.rs"]
mod delivery_readback_match;

use delivery_readback_match::{DeliveryWitness, ExpectedMessage, ReadbackPlan};

#[test]
fn ack_requires_positive_integer_timestamp_and_known_status() {
    assert!(ReadbackPlan::new(Some(0), Some(7)).is_none());
    assert!(ReadbackPlan::new(Some(1), None).is_none());
    assert!(ReadbackPlan::new(Some(2), Some(0)).is_none());
    assert!(ReadbackPlan::new(Some(1), Some(u64::MAX)).is_none());
    assert_eq!(ReadbackPlan::new(Some(1), Some(7)).unwrap().before(), 8);
    assert_eq!(ReadbackPlan::new(Some(2), Some(7)).unwrap().before(), 8);
    assert_eq!(ReadbackPlan::new(Some(1), Some(7)).unwrap().timestamp(), 7);
}

#[test]
fn receipt_requires_exact_room_sender_nonce_timestamp_and_text() {
    let expected = ExpectedMessage {
        chat_id: "room",
        own_guid: "own",
        payload_id: "nonce",
        text: "exact",
    };
    let plan = ReadbackPlan::new(Some(1), Some(7)).unwrap();
    let correct = DeliveryWitness {
        chat_id: Some("room"),
        sender: Some("own"),
        payload_id: Some("nonce"),
        timestamp: Some(7),
        text: Some("exact"),
    };
    assert!(plan.matches(&expected, &correct));
    for wrong in [
        DeliveryWitness {
            chat_id: Some("foreign"),
            ..correct
        },
        DeliveryWitness {
            sender: Some("foreign"),
            ..correct
        },
        DeliveryWitness {
            payload_id: Some("other"),
            ..correct
        },
        DeliveryWitness {
            timestamp: Some(8),
            ..correct
        },
        DeliveryWitness {
            text: Some("different"),
            ..correct
        },
        DeliveryWitness {
            text: None,
            ..correct
        },
    ] {
        assert!(!plan.matches(&expected, &wrong));
    }
}
