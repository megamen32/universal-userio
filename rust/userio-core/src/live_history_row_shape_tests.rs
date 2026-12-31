use super::*;
fn shape() -> Value {
    json!({"scope":{"account_ref":"telegram:fixture","conversation_id":"room","peer_id":"peer","channel":"telegram"},
        "source":{"account_ref":"telegram:fixture","conversation_id":"room","peer_id":"peer","channel":"telegram",
            "message_id":"fixture:77","provider_message_id":"77","direction":"incoming"},
        "author_id_chars":1,"text_chars":0,"media_count":0,"reply_to_is_string":true,
        "thread_id_is_string":true,"at":1700000077})
}
#[test]
fn actual_ordinary_scope_and_exact_boundaries_match_legacy() {
    assert_eq!(evaluate(&shape()), Ok(json!({"valid":true})));
    let mut limit = shape();
    limit["author_id_chars"] = json!(512);
    limit["text_chars"] = json!(1_000_000);
    limit["media_count"] = json!(100);
    limit["source"]["message_id"] = json!("я".repeat(512));
    limit["source"]["provider_message_id"] = json!("界".repeat(256));
    assert_eq!(evaluate(&limit), Ok(json!({"valid":true})));
    for key in ["account_ref", "conversation_id", "peer_id", "channel"] {
        let mut input = shape();
        input["source"][key] = json!("foreign");
        assert_eq!(evaluate(&input), Ok(json!({"valid":false})), "{key}");
    }
}
#[test]
fn malformed_types_and_counts_fail_closed_without_content_or_poll() {
    for (key, value) in [
        ("author_id_chars", json!(0)),
        ("author_id_chars", json!(513)),
        ("text_chars", json!(1_000_001)),
        ("media_count", json!(101)),
        ("text_chars", json!(true)),
        ("media_count", Value::Null),
        ("reply_to_is_string", json!(false)),
        ("thread_id_is_string", json!(1)),
        ("at", json!(0)),
        ("at", json!(true)),
    ] {
        let mut input = shape();
        input[key] = value;
        assert_eq!(evaluate(&input), Ok(json!({"valid":false})), "{key}");
    }
    let mut input = shape();
    input["source"]["direction"] = json!("invalid");
    assert_eq!(evaluate(&input), Ok(json!({"valid":false})));
    input = shape();
    input["poll"] = json!({"secret":"fixture"});
    assert_eq!(evaluate(&input), Err("invalid_request"));
}
#[test]
fn existing_raw_plan_and_projected_observation_share_shape_validation() {
    let input = shape();
    let raw =
        json!({"source":input["source"],"author":{"id":"a"},"text":"","media":[],"at":input["at"]});
    let raw_shape = RowShape::from_item(&raw).unwrap();
    let projected = RowShape::from_observation(&input).unwrap();
    assert_eq!(
        raw_shape.validate(&input["scope"]),
        projected.validate(&input["scope"])
    );
    let mut invalid = raw.clone();
    invalid["source"]["thread_id"] = Value::Null;
    assert!(RowShape::from_item(&invalid)
        .unwrap()
        .validate(&input["scope"])
        .is_none());
}
