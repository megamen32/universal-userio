use serde_json::{json, Value};
use userio_core::command::execute_pure;

#[test]
fn normalized_semantic_chunks_match_frozen_python_boundaries() {
    let rows: Value = serde_json::from_str(include_str!("fixtures/semantic_chunk_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let id = format!("chunk-{}", row["id"]);
        let request = json!({"version":1,"request_id":id,"operation":"semantic.chunk_text",
            "input":{"text":row["text"],"size":row["size"]}});
        assert_eq!(execute_pure(&request), json!({"version":1,"request_id":id,"ok":true,
            "result":{"chunks":row["chunks"]}}), "{id}");
    }
}

#[test]
fn malformed_partition_wire_does_not_produce_chunks() {
    for input in [
        json!({"text":"abc","size":0}), json!({"text":"abc","size":-1}),
        json!({"text":"abc","size":true}), json!({"text":123,"size":4}),
        json!({"text":" abc","size":2}), json!({"text":"a  b","size":2}),
        json!({"text":"abc","size":2,"extra":false}),
    ] {
        let request = json!({"version":1,"request_id":"bad","operation":"semantic.chunk_text","input":input});
        assert_eq!(execute_pure(&request),json!({"version":1,"request_id":"bad","ok":false,
            "error":{"code":"invalid_request"}}));
    }
}
