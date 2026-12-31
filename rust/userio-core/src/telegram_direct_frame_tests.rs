use super::*;
use serde_json::{json, Value};

#[test]
fn exact_legacy_direct_message_frame_reference() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../tests/fixtures/telegram_direct_frame.json")).unwrap();
    for case in cases {
        let got = match decode(&case["payload"], 100.0) {
            Ok(Frame::EventRequiresSeparateHandler) => json!({"frame":"event"}),
            Ok(Frame::Direct(frame)) => json!({"frame":"direct",
                "account":frame.claimed_account,"route":frame.claimed_route,
                "peer":frame.message.metadata.peer_id,"message_id":frame.message.metadata.message_id,
                "suffix":frame.legacy_suffix()}),
            Err(FrameError::ScopeShapeDenied) => json!({"error":"inbound_scope_denied"}),
            Err(FrameError::Envelope(EnvelopeError::Metadata(e))) => {
                json!({"error":e.legacy_message()})
            }
            Err(e) => panic!("unsupported fixture failure {e:?}"),
        };
        assert_eq!(got, case["expected"], "{case}");
    }
}
