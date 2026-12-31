use super::*;
use serde_json::{json, Value};

fn inputs() -> (
    Vec<SummaryMetadata<'static>>,
    Vec<ConversationMetadata<'static>>,
) {
    let rows = [
        ("boundary", 913600.0),
        ("stale", 913599.0),
        ("gone", 999999.0),
        ("group", 999999.0),
        ("mail", 999999.0),
        ("matrix", 999999.0),
        ("bot", 999999.0),
        ("unknown", 999999.0),
        ("blank", 999999.0),
    ];
    let summaries = rows
        .into_iter()
        .map(|(conversation, updated_at)| SummaryMetadata {
            owner: "a",
            conversation,
            updated_at,
        })
        .collect();
    let rows = [
        ("boundary", " Telegram ", Some(" Direct ")),
        ("stale", "telegram", Some("direct")),
        ("group", "telegram", Some("group")),
        ("mail", " EMAIL:fixture ", Some("direct")),
        ("matrix", "Matrix:fixture", Some("direct")),
        ("bot", "CHATGPT:fixture", Some("direct")),
        ("unknown", "telegram", None),
        ("blank", "telegram", Some(" ")),
    ];
    let conversations = rows
        .into_iter()
        .map(|(id, source, kind)| ConversationMetadata {
            owner: "a",
            id,
            source,
            kind,
        })
        .collect();
    (summaries, conversations)
}

#[test]
fn actual_legacy_stale_metadata_reference() {
    let (mut summaries, conversations) = inputs();
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/summary_retention_private_plan.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let observed = case["observed_order"].as_array().unwrap();
        summaries.sort_by_key(|s| {
            observed
                .iter()
                .position(|v| v.as_str() == Some(s.conversation))
                .unwrap()
        });
        let settings = ProjectedOwnerSettings {
            owner: "a",
            context_projection: &case["projection"],
        };
        let got = stale_candidates("a", &settings, 1000000.0, &summaries, &conversations).unwrap();
        assert_eq!(json!(got), case["expected"], "{case}");
    }
}

#[test]
fn foreign_duplicate_or_malformed_snapshot_fails_closed() {
    let (mut summaries, mut conversations) = inputs();
    let projection = json!({"context":{"summary_retention_days":1,"cache_channels":{"telegram":true},"cache_conversation_kinds":{"direct":true}}});
    let settings = ProjectedOwnerSettings {
        owner: "a",
        context_projection: &projection,
    };
    assert_eq!(
        stale_candidates("foreign", &settings, 1000000.0, &summaries, &conversations),
        Err(IncoherentFacts)
    );
    summaries[0].owner = "foreign";
    assert_eq!(
        stale_candidates("a", &settings, 1000000.0, &summaries, &conversations),
        Err(IncoherentFacts)
    );
    summaries[0].owner = "a";
    conversations[0].owner = "foreign";
    assert_eq!(
        stale_candidates("a", &settings, 1000000.0, &summaries, &conversations),
        Err(IncoherentFacts)
    );
    conversations[0].owner = "a";
    summaries[1].conversation = summaries[0].conversation;
    assert_eq!(
        stale_candidates("a", &settings, 1000000.0, &summaries, &conversations),
        Err(IncoherentFacts)
    );
    summaries[1].conversation = "stale";
    summaries[1].updated_at = f64::NAN;
    assert_eq!(
        stale_candidates("a", &settings, 1000000.0, &summaries, &conversations),
        Err(IncoherentFacts)
    );
    let invalid = json!({"context":{"summary_retention_days":3651,"cache_channels":{"telegram":1},"cache_conversation_kinds":{"direct":true}}});
    let settings = ProjectedOwnerSettings {
        owner: "a",
        context_projection: &invalid,
    };
    assert_eq!(
        stale_candidates("a", &settings, 1000000.0, &summaries, &conversations),
        Err(IncoherentFacts)
    );
}
