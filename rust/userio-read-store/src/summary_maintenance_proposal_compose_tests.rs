use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::VerifiedConfiguredOwner, ReadStore,
};
use rusqlite::Connection;
use serde_json::{json, Value};

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT,created_at REAL);
        CREATE TABLE settings(key TEXT,value TEXT);
        INSERT INTO users VALUES('fixture-owner','fixture-display','owner',1);
        INSERT INTO settings VALUES('service_owner_user_id','fixture-owner'); PRAGMA query_only=ON;").unwrap();
    ReadStore { connection }
}
fn verified(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    let token = "fictional-summary-maintenance";
    let receipt = configured_service_match(&format!("Bearer {token}"), token)
        .unwrap()
        .unwrap();
    store.observe_configured_owner(receipt).unwrap()
}
fn summary<'a>(conversation: &'a str, updated_at: f64) -> SummaryMetadata<'a> {
    SummaryMetadata {
        owner: "fixture-owner",
        conversation,
        updated_at,
    }
}
fn conversation<'a>(id: &'a str) -> ConversationMetadata<'a> {
    ConversationMetadata {
        owner: "fixture-owner",
        id,
        source: "telegram",
        kind: Some("direct"),
    }
}
fn text<'a>(conversation: &'a str, summary: &'a str) -> SummaryTextFacts<'a> {
    SummaryTextFacts {
        owner: "fixture-owner",
        conversation,
        summary,
    }
}
fn projection(retention: u32, enabled: bool) -> Value {
    json!({"context":{"summary_token_budget":64,"summary_retention_days":retention,"cache_channels":{"telegram":enabled},"cache_conversation_kinds":{"direct":true}}})
}
fn snapshot<'a>(
    settings: &'a Value,
    sampled_now: Option<f64>,
    summaries: &'a [SummaryMetadata<'a>],
    texts: &'a [SummaryTextFacts<'a>],
    conversations: &'a [ConversationMetadata<'a>],
) -> SummaryMaintenanceSnapshot<'a> {
    SummaryMaintenanceSnapshot {
        settings: ProjectedOwnerSettings {
            owner: "fixture-owner",
            context_projection: settings,
        },
        sampled_now,
        summaries,
        texts,
        conversations,
    }
}

#[test]
fn exact_fictional_prefix_order_even_stale_then_metadata_order_delete_candidates() {
    let store = fixture();
    let retained = verified(&store);
    let seen = retained.observe_earliest_bootstrap(&store).unwrap();
    let settings = projection(1, true);
    let summaries = [
        summary("stale", 913599.0),
        summary("fresh", 999999.0),
        summary("boundary", 913600.0),
    ];
    let conversations = [
        conversation("stale"),
        conversation("fresh"),
        conversation("boundary"),
    ];
    let long = format!("\u{1c} {} ", "x".repeat(200));
    let texts = [
        text("fresh", "  fictional  "),
        text("stale", &long),
        text("boundary", "already"),
    ];
    let plan = compose_summary_maintenance_proposals(
        &seen,
        &snapshot(
            &settings,
            Some(1000000.0),
            &summaries,
            &texts,
            &conversations,
        ),
    )
    .unwrap();
    assert_eq!(
        plan.trim_first
            .iter()
            .map(|row| row.conversation)
            .collect::<Vec<_>>(),
        ["fresh", "stale"]
    );
    assert_eq!(plan.trim_first[0].proposed_summary, "fictional");
    assert_eq!(plan.trim_first[1].proposed_summary, "x".repeat(192));
    assert_eq!(plan.stale_after, ["stale"]);
    assert_eq!(plan.missing, MISSING);
}

#[test]
fn retention_zero_no_clock_sample_and_stale_order_is_independent() {
    let store = fixture();
    let retained = verified(&store);
    let seen = retained.observe_earliest_bootstrap(&store).unwrap();
    let settings = projection(0, false);
    let summaries = [summary("disabled", 1.0), summary("gone", 2.0)];
    let conversations = [conversation("disabled")];
    let texts = [text("gone", "  fictional  "), text("disabled", "already")];
    let plan = compose_summary_maintenance_proposals(
        &seen,
        &snapshot(&settings, None, &summaries, &texts, &conversations),
    )
    .unwrap();
    assert_eq!(plan.trim_first[0].conversation, "gone");
    assert_eq!(plan.stale_after, ["disabled", "gone"]);
    assert!(matches!(
        compose_summary_maintenance_proposals(
            &seen,
            &snapshot(&settings, Some(1.0), &summaries, &texts, &conversations)
        ),
        Err(SummaryMaintenanceError::InvalidTimeSample)
    ));
}

#[test]
fn incomplete_duplicate_foreign_or_unverified_budget_refuses_whole_plan() {
    let store = fixture();
    let retained = verified(&store);
    let seen = retained.observe_earliest_bootstrap(&store).unwrap();
    let settings = projection(1, true);
    let summaries = [summary("same", 1.0)];
    let conversations = [conversation("same")];
    assert!(matches!(
        compose_summary_maintenance_proposals(
            &seen,
            &snapshot(&settings, Some(1.0), &summaries, &[], &conversations)
        ),
        Err(SummaryMaintenanceError::DuplicateOrMissingMetadata)
    ));
    let texts = [text("same", "fixture"), text("same", "fixture")];
    assert!(matches!(
        compose_summary_maintenance_proposals(
            &seen,
            &snapshot(&settings, Some(1.0), &summaries, &texts, &conversations)
        ),
        Err(SummaryMaintenanceError::DuplicateOrMissingMetadata)
    ));
    let mut foreign = text("same", "fixture");
    foreign.owner = "foreign-owner";
    assert!(matches!(
        compose_summary_maintenance_proposals(
            &seen,
            &snapshot(&settings, Some(1.0), &summaries, &[foreign], &conversations)
        ),
        Err(SummaryMaintenanceError::ForeignOwner)
    ));
    let texts = [text("same", "fixture")];
    assert!(matches!(
        compose_summary_maintenance_proposals(
            &seen,
            &snapshot(&settings, None, &summaries, &texts, &conversations)
        ),
        Err(SummaryMaintenanceError::InvalidTimeSample)
    ));
    let mut invalid = projection(1, true);
    invalid["context"]["summary_token_budget"] = json!(0);
    assert!(matches!(
        compose_summary_maintenance_proposals(
            &seen,
            &snapshot(&invalid, Some(1.0), &summaries, &texts, &conversations)
        ),
        Err(SummaryMaintenanceError::InvalidContextProjection)
    ));
}
