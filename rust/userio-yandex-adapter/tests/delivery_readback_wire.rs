// Shared literal legacy-vs-native Xiva fixture, no session creation or transport.
use serde_json::{json, Value};
use userio_yandex_adapter::{
    plan_delivery_readback, DeliveryExpectation, DeliveryObservationError,
};

#[test]
fn exact_wire_observation_matches_the_legacy_contract() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/yandex_delivery_readback.json")).unwrap();
    let expected = &fixture["expected"];
    for case in fixture["cases"].as_array().unwrap() {
        let plan = plan_delivery_readback(
            &case["ack"],
            DeliveryExpectation {
                chat_id: expected["chat_id"].as_str().unwrap(),
                own_guid: expected["own_guid"].as_str().unwrap(),
                payload_id: expected["payload_id"].as_str().unwrap(),
                text: expected["text"].as_str().unwrap(),
            },
        );
        let name = case["name"].as_str().unwrap();
        assert_eq!(plan.is_ok(), case["ack_ok"] == true, "{name}");
        if plan.is_err() {
            assert_eq!(
                plan.err(),
                Some(DeliveryObservationError::UnconfirmedAck),
                "{name}"
            );
            continue;
        }
        if let Ok(plan) = plan {
            assert_eq!(
                plan.history_request(),
                json!({
                    "ChatId":expected["chat_id"], "MaxTimestamp":case["ack"]["MessageInfo"]["TimestampMcs"].as_u64().unwrap() + 1,
                    "Limit":1, "ChatDataFilter":{}
                }),
                "{name}"
            );
            let result = plan.verify(&case["page"]);
            assert_eq!(result.is_ok(), case["accepted"] == true, "{name}");
            if result.is_err() {
                assert_eq!(
                    result.err(),
                    Some(DeliveryObservationError::MissingWitness),
                    "{name}"
                );
                continue;
            }
            if let Ok(result) = result {
                assert_eq!(
                    result,
                    json!({"receipt":case["ack"]["MessageInfo"]["TimestampMcs"].as_u64().unwrap().to_string(),
                    "chat":case["page"]["Chats"][0]}),
                    "{name}"
                );
            }
        }
    }
}
