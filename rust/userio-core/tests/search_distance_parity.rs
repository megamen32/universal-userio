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

#[test]
fn fuzzy_candidate_matches_python_reference() {
    let rows: Value = serde_json::from_str(include_str!("fixtures/search_fuzzy_score_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let id = format!("fuzzy-{}", row["id"]);
        let text = row["text"].as_str().unwrap();
        let exact: Vec<_> = row["tokens"].as_array().unwrap().iter()
            .map(|token| text.contains(token.as_str().unwrap())).collect();
        let request = json!({"version":1,"request_id":id,"operation":"search.fuzzy_score",
            "input":{"tokens":row["tokens"],"exact":exact,"words":row["words"]}});
        assert_eq!(execute_pure(&request), json!({"version":1,"request_id":id,"ok":true,
            "result":{"score":row["score"]}}), "{id}");
    }
}

#[test]
fn invalid_candidate_score_wire_is_not_ranked() {
    for input in [
        json!({"tokens":["alpha"],"exact":[],"words":["alpah"]}),
        json!({"tokens":[1],"exact":[false],"words":["alpah"]}),
        json!({"tokens":["alpha"],"exact":[0],"words":["alpah"]}),
        json!({"tokens":["alpha"],"exact":[false],"words":[null]}),
        json!({"tokens":["alpha"],"exact":[false],"words":["alpah"],"extra":0}),
    ] {
        let request = json!({"version":1,"request_id":"invalid","operation":"search.fuzzy_score","input":input});
        assert_eq!(execute_pure(&request), json!({"version":1,"request_id":"invalid","ok":false,
            "error":{"code":"invalid_request"}}));
    }
}

#[test]
fn fts_terms_match_frozen_python_parameters() {
    let rows: Value = serde_json::from_str(include_str!("fixtures/search_fts_terms_v1.json")).unwrap();
    for row in rows.as_array().unwrap() {
        let id = format!("fts-{}", row["id"]);
        let request = json!({"version":1,"request_id":id,"operation":"search.fts_terms",
            "input":{"tokens":row["tokens"]}});
        assert_eq!(execute_pure(&request), json!({"version":1,"request_id":id,"ok":true,
            "result":{"exact":row["exact"],"fuzzy":row["fuzzy"]}}), "{id}");
    }
}

#[test]
fn fts_terms_reject_invalid_wire_values() {
    for input in [
        json!({"tokens":"abc"}), json!({"tokens":[null]}),
        json!({"tokens":[true]}), json!({"tokens":["abc"],"extra":false}), json!({}),
    ] {
        let request = json!({"version":1,"request_id":"invalid","operation":"search.fts_terms","input":input});
        assert_eq!(execute_pure(&request), json!({"version":1,"request_id":"invalid","ok":false,
            "error":{"code":"invalid_request"}}));
    }
}
