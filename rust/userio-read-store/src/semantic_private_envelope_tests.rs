use super::*;

fn coverage() -> Value {
    json!({"text":{"messages":2,"conversations":1,"exact":true},
        "semantic":{"checkpoint":7,"max_rowid":10,"live_messages":2,"indexed_messages":1,
          "pending":1,"errors":0,"partial":0,"indexed_chunks":2,"scope_conversations":0,"coverage_ratio":0.5,"complete":false}})
}

fn hit(kind: &str) -> Value {
    json!({"message_id":"fictional-id","conversation_id":"fictional-chat","match_type":kind,
        "analysis_policy":{"allowed":false}})
}

#[test]
fn legacy_success_exact_fields_and_hybrid_mode_even_when_final_page_exact_only() {
    let body = render_successful_semantic_envelope(
        vec![hit("exact")],
        coverage(),
        ModeUsed::Hybrid,
        "fictional-configured-model",
        1024,
        3,
        1,
    )
    .unwrap();
    assert_eq!(body.as_object().unwrap().len(), 5);
    assert_eq!(body["scope"], "message");
    assert_eq!(body["results"][0]["match_type"], "exact");
    assert_eq!(body["results"][0]["analysis_policy"]["allowed"], false);
    assert_eq!(body["mode_used"], "hybrid");
    assert_eq!(
        body["semantic"],
        json!({"available":true,"reason":"","dimensions":1024,
        "model":"fictional-configured-model","candidates":3})
    );
    assert_eq!(body["coverage"], coverage());
}

#[test]
fn successful_zero_hits_still_semantic_available_and_text_mode() {
    let body = render_successful_semantic_envelope(
        vec![],
        coverage(),
        ModeUsed::Text,
        "fictional-configured-model",
        1024,
        0,
        20,
    )
    .unwrap();
    assert_eq!(body["results"], json!([]));
    assert_eq!(body["mode_used"], "text");
    assert_eq!(body["semantic"]["available"], true);
    assert_eq!(body["semantic"]["candidates"], 0);
}

#[test]
fn unsupported_or_incoherent_projection_refuses_not_fabricates_coverage() {
    assert!(render_successful_semantic_envelope(
        vec![hit("fuzzy")],
        coverage(),
        ModeUsed::Text,
        "fixture",
        1024,
        1,
        1
    )
    .is_err());
    assert!(render_successful_semantic_envelope(
        vec![hit("semantic")],
        json!({"text":{}}),
        ModeUsed::Semantic,
        "fixture",
        1024,
        1,
        1
    )
    .is_err());
    assert!(render_successful_semantic_envelope(
        vec![],
        coverage(),
        ModeUsed::Semantic,
        "fixture",
        1024,
        1,
        1
    )
    .is_err());
    assert!(render_successful_semantic_envelope(
        vec![hit("semantic")],
        coverage(),
        ModeUsed::Semantic,
        "fixture",
        1024,
        0,
        1
    )
    .is_err());
    assert!(render_successful_semantic_envelope(
        vec![hit("exact"), hit("exact")],
        coverage(),
        ModeUsed::Text,
        "fixture",
        1024,
        2,
        1
    )
    .is_err());
}
