use serde_json::{json, Value};
use userio_core::command::execute_pure;

#[test]
fn context_tokens_match_frozen_python_lexemes() {
    let rows: Value =
        serde_json::from_str(include_str!("fixtures/context_budget_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let id = format!("estimate-{}", row["id"]);
        let request = json!({"version":1,"request_id":id,"operation":"context.estimate_tokens",
            "input":{"text":row["estimate_text"]}});
        assert_eq!(execute_pure(&request), json!({"version":1,"request_id":id,"ok":true,
            "result":{"tokens":row["estimated"]}}));
        let limit = row["limit"].as_i64().unwrap().max(0);
        let id = format!("prefix-{}", row["id"]);
        let request = json!({"version":1,"request_id":id,"operation":"context.prefix_tokens",
            "input":{"text":row["prefix_text"],"limit":limit}});
        assert_eq!(execute_pure(&request), json!({"version":1,"request_id":id,"ok":true,
            "result":{"prefix":row["prefix"]}}));
    }
}

#[test]
fn context_commands_reject_invalid_wire_values() {
    for input in [json!({"text":"abc","limit":-1}), json!({"text":"abc","limit":true}),
        json!({"text":123,"limit":2}), json!({"text":"abc","limit":1,"extra":false})] {
        let request = json!({"version":1,"request_id":"bad","operation":"context.prefix_tokens","input":input});
        assert_eq!(execute_pure(&request), json!({"version":1,"request_id":"bad","ok":false,
            "error":{"code":"invalid_request"}}));
    }
}

#[test]
fn context_allocation_matches_frozen_python_planner() {
    let rows: Value =
        serde_json::from_str(include_str!("fixtures/context_allocation_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let id = format!("allocate-{}", row["id"]);
        let available = row["available"].as_i64().unwrap().max(0);
        let request = json!({"version":1,"request_id":id,"operation":"context.allocate_tokens",
            "input":{"needs":row["needs"],"available":available}});
        assert_eq!(execute_pure(&request),json!({"version":1,"request_id":id,"ok":true,
            "result":{"allocations":row["allocations"]}}));
    }
}

#[test]
fn context_suffix_matches_frozen_python_selection() {
    let rows: Value = serde_json::from_str(include_str!("fixtures/context_suffix_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let id = format!("suffix-{}", row["id"]);
        let request = json!({"version":1,"request_id":id,"operation":"context.select_suffix",
            "input":{"metadata":row["metadata"],"token_limit":row["token_limit"]}});
        assert_eq!(execute_pure(&request), json!({"version":1,"request_id":id,"ok":true,
            "result":{"start":row["start"],"available":row["available"]}}), "{id}");
    }
}

#[test]
fn context_suffix_rejects_invalid_wire_values() {
    for input in [
        json!({"metadata":[1],"token_limit":2}),
        json!({"metadata":"abc","token_limit":2}),
        json!({"metadata":["abc"],"token_limit":true}),
        json!({"metadata":["abc"],"token_limit":-1}),
        json!({"metadata":["abc"],"token_limit":2,"extra":false}),
    ] {
        let request = json!({"version":1,"request_id":"bad","operation":"context.select_suffix","input":input});
        assert_eq!(execute_pure(&request),json!({"version":1,"request_id":"bad","ok":false,
            "error":{"code":"invalid_request"}}));
    }
}
