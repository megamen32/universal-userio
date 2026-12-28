use serde_json::Value;
use userio_core::peer_identity::{conversation_key, PeerLexemes};

#[test]
fn persisted_peer_keys_match_python_reference() {
    let fixtures: Value = serde_json::from_str(include_str!("fixtures/peer_identity_v1.json")).unwrap();
    for row in fixtures.as_array().unwrap() {
        let p = &row["lexemes"];
        let key = conversation_key(PeerLexemes {
            source: p["source"].as_str().unwrap(),
            account_ref: p["account_ref"].as_str().unwrap(),
            peer_id: p["peer_id"].as_str().unwrap(),
            sender: p["sender"].as_str().unwrap(),
            sender_folded: p["sender_folded"].as_str().unwrap(),
            telegram_numeric_peer: p["telegram_numeric_peer"].as_bool().unwrap(),
            native_sms: p["native_sms"].as_bool().unwrap(),
        });
        assert_eq!(key, row["expected"].as_str().unwrap(), "case {}", row["id"]);
    }
}
