use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Message {
    owner: String,
    conversation: String,
    rowid: i64,
    body_kind: String,
    deleted: bool,
}
#[derive(Deserialize)]
struct State {
    owner: String,
    fingerprint: String,
    rowid: i64,
    state: String,
}
#[derive(Deserialize, Clone, Copy)]
struct Counts {
    indexed: u64,
    chunks: u64,
    failed: u64,
    partial: u64,
    complete_through: i64,
    stopped: u8,
}
#[derive(Deserialize)]
struct Expected {
    indexed: u64,
    chunks: u64,
    failed: u64,
    partial: u64,
    complete_through: Option<i64>,
    stopped: u8,
    priority_indexed: u64,
}
#[derive(Deserialize)]
struct Fixture {
    owner: String,
    fingerprint: String,
    checkpoint: i64,
    limit: i64,
    priority_ids: Vec<String>,
    messages: Vec<Message>,
    states: Vec<State>,
    priority_result: Counts,
    tail_result: Counts,
    expected_priority: Vec<i64>,
    expected_tail: Vec<i64>,
    expected_result: Expected,
    exhausted_priority_result: Counts,
    exhausted_result: Expected,
}
fn fixture() -> Fixture {
    serde_json::from_str(include_str!(
        "../tests/fixtures/semantic_backfill_batch.json"
    ))
    .unwrap()
}
fn messages(f: &Fixture) -> Vec<BackfillMessageMetadata<'_>> {
    f.messages
        .iter()
        .filter(|m| m.owner == f.owner)
        .map(|m| BackfillMessageMetadata {
            owner: &m.owner,
            conversation_id: &m.conversation,
            rowid: m.rowid,
            deleted: m.deleted,
            has_sql_nonblank_body: m.body_kind != "spaces",
        })
        .collect()
}
fn states(f: &Fixture) -> Vec<BackfillStateMetadata<'_>> {
    f.states
        .iter()
        .filter(|s| s.owner == f.owner && s.fingerprint == f.fingerprint)
        .map(|s| BackfillStateMetadata {
            owner: &s.owner,
            fingerprint: &s.fingerprint,
            message_rowid: s.rowid,
            state: &s.state,
        })
        .collect()
}
fn observed(f: &Fixture, r: Counts) -> ObservedIndexResult<'_> {
    ObservedIndexResult {
        owner: &f.owner,
        fingerprint: &f.fingerprint,
        indexed: r.indexed,
        chunks: r.chunks,
        failed: r.failed,
        partial: r.partial,
        complete_through: r.complete_through,
        stopped: r.stopped != 0,
    }
}
fn report(e: &Expected) -> LegacyBackfillReport {
    LegacyBackfillReport {
        indexed: e.indexed,
        chunks: e.chunks,
        failed: e.failed,
        partial: e.partial,
        stopped: e.stopped != 0,
        complete_through: e.complete_through,
        priority_indexed: e.priority_indexed,
    }
}

#[test]
fn shared_legacy_priority_tail_and_result_merge() {
    let f = fixture();
    let ids = f
        .priority_ids
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let m = messages(&f);
    let s = states(&f);
    let priority = plan_priority_backfill(
        &f.owner,
        &f.fingerprint,
        f.checkpoint,
        f.limit,
        &ids,
        &m,
        &s,
    )
    .unwrap();
    assert_eq!(priority.rowids(), f.expected_priority.as_slice());
    let tail = plan_tail_backfill(&priority, Some(observed(&f, f.priority_result)), &m).unwrap();
    assert_eq!(tail.remaining(), 2);
    assert_eq!(tail.rowids(), f.expected_tail.as_slice());
    assert_eq!(
        merge_backfill_observations(&tail, Some(observed(&f, f.tail_result))).unwrap(),
        report(&f.expected_result)
    );
}

#[test]
fn exhausted_priority_keeps_legacy_report_without_tail_or_fake_completion() {
    let f = fixture();
    let ids = f
        .priority_ids
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let priority = plan_priority_backfill(
        &f.owner,
        &f.fingerprint,
        f.checkpoint,
        2,
        &ids,
        &messages(&f),
        &states(&f),
    )
    .unwrap();
    let tail = plan_tail_backfill(
        &priority,
        Some(observed(&f, f.exhausted_priority_result)),
        &[],
    )
    .unwrap();
    assert_eq!(tail.remaining(), 0);
    assert_eq!(
        merge_backfill_observations(&tail, None).unwrap(),
        report(&f.exhausted_result)
    );
}

#[test]
fn foreign_namespace_and_missing_or_impossible_result_refused() {
    let f = fixture();
    let ids = f
        .priority_ids
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let m = messages(&f);
    let mut s = states(&f);
    let priority = plan_priority_backfill(
        &f.owner,
        &f.fingerprint,
        f.checkpoint,
        f.limit,
        &ids,
        &m,
        &s,
    )
    .unwrap();
    assert!(matches!(
        plan_tail_backfill(&priority, None, &m),
        Err(IncoherentBackfillFacts)
    ));
    let mut wrong = observed(&f, f.priority_result);
    wrong.indexed = 100;
    assert!(matches!(
        plan_tail_backfill(&priority, Some(wrong), &m),
        Err(IncoherentBackfillFacts)
    ));
    s.push(BackfillStateMetadata {
        owner: &f.owner,
        fingerprint: "foreign",
        message_rowid: 100,
        state: "indexed",
    });
    assert!(matches!(
        plan_priority_backfill(
            &f.owner,
            &f.fingerprint,
            f.checkpoint,
            f.limit,
            &ids,
            &m,
            &s
        ),
        Err(IncoherentBackfillFacts)
    ));
}

#[test]
fn exact_first_hundred_priority_items_and_limit_clamp() {
    let ids = vec!["p"; 100];
    let mut scope = ids;
    scope.push("q");
    let rows: Vec<_> = (0..405)
        .rev()
        .map(|id| BackfillMessageMetadata {
            owner: "fixture-a",
            conversation_id: if id == 0 { "q" } else { "p" },
            rowid: id,
            deleted: false,
            has_sql_nonblank_body: true,
        })
        .collect();
    let low = plan_priority_backfill("fixture-a", "namespace-a", 0, 0, &scope, &rows, &[]).unwrap();
    assert_eq!(low.rowids(), [1]);
    let high =
        plan_priority_backfill("fixture-a", "namespace-a", 0, 1000, &scope, &rows, &[]).unwrap();
    assert_eq!(high.rowids().len(), 400);
    assert_eq!(high.rowids()[399], 400);
}
