use serde_json::{json, Value};
use userio_core::command::execute_pure;

#[test]
fn distance_matches_python_reference() {
    let rows: Value =
        serde_json::from_str(include_str!("fixtures/search_distance_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let id = format!("distance-{}", row["id"]);
        let request = json!({"version":1,"request_id":id,"operation":"search.edit_distance",
            "input":{"a":row["a"],"b":row["b"],"maximum":row["maximum"]}});
        if row["maximum"].as_i64().unwrap() < 0 {
            // The Python compatibility boundary handles this legacy case.
            assert_eq!(execute_pure(&request), json!({"version":1,"request_id":id,"ok":false,
                "error":{"code":"invalid_request"}}));
        } else {
            assert_eq!(execute_pure(&request), json!({"version":1,"request_id":id,"ok":true,
                "result":{"distance":row["distance"]}}));
        }
    }
}

#[test]
fn invalid_distance_wire_values_are_not_ranked() {
    for input in [json!({"a":"abc","b":"abc","maximum":true}),
        json!({"a":123,"b":"abc","maximum":1}),
        json!({"a":"abc","b":"abc","maximum":1,"extra":0})] {
        let request = json!({"version":1,"request_id":"invalid","operation":"search.edit_distance",
            "input":input});
        assert_eq!(execute_pure(&request), json!({"version":1,"request_id":"invalid","ok":false,
            "error":{"code":"invalid_request"}}));
    }
}
