use serde_json::{json, Value};
use userio_core::command::execute_pure;

#[test]
fn native_span_normalization_matches_frozen_python_results() {
    let rows: Value = serde_json::from_str(include_str!("fixtures/draft_formatting_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let req = json!({"version":1,"request_id":row["id"],"operation":"draft.normalize_spans",
            "input":{"text":row["text"],"entities":row["native_entities"]}});
        assert_eq!(execute_pure(&req), json!({"version":1,"request_id":row["id"],"ok":true,
            "result":{"spans":row["expected"]}}), "{}", row["id"]);
    }
}

#[test]
fn native_span_normalization_rejects_invalid_raw_wire() {
    for entities in [
        json!([{"type":"bold","offset":true,"length":1}]),
        json!([{"type":"bold","offset":0,"length":1.0}]),
        json!([{"type":"bold","offset":1,"length":1}]),
        json!([{"type":"bold","offset":0,"length":2,"extra":null}]),
        json!([{"type":"link","offset":0,"length":2,"url":"https://x\u{001c}"}]),
    ] {
        let req = json!({"version":1,"request_id":"invalid","operation":"draft.normalize_spans",
            "input":{"text":"😀a","entities":entities}});
        assert_eq!(execute_pure(&req), json!({"version":1,"request_id":"invalid","ok":true,
            "result":{"spans":[]}}));
    }
}
