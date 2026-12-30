use serde_json::{json, Value};
use userio_core::command::execute_pure;
use userio_core::peer_identity::{conversation_key, PeerLexemes};

#[test]
fn persisted_peer_keys_match_python_reference() {
    let fixtures: Value = serde_json::from_str(include_str!("fixtures/peer_identity_v1.json")).unwrap();
    assert_eq!(fixtures.as_array().unwrap().len(),35);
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
        let request_id=format!("peer-{}",row["id"]);
        let request=json!({"version":1,"request_id":request_id,
                           "operation":"peer.conversation_key","input":p});
        assert_eq!(execute_pure(&request),
                   json!({"version":1,"request_id":request_id,"ok":true,
                          "result":{"conversation_key":row["expected"]}}));
    }
}

#[test]
fn peer_command_requires_explicit_python_lexemes() {
    let source: Value=serde_json::from_str(include_str!("fixtures/peer_identity_v1.json")).unwrap();
    let mut request=json!({"version":1,"request_id":"peer-invalid",
        "operation":"peer.conversation_key","input":source[0]["lexemes"]});
    request["input"].as_object_mut().unwrap().remove("sender_folded");
    assert_eq!(execute_pure(&request)["error"]["code"], "invalid_request");
    request["input"]=source[0]["lexemes"].clone();
    request["input"]["telegram_numeric_peer"]=json!(1);
    assert_eq!(execute_pure(&request)["error"]["code"], "invalid_request");
}
