use super::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Message {
    owner: String,
    rowid: i64,
    body_kind: String,
    deleted: bool,
}
#[derive(Deserialize)]
struct Hint {
    owner: String,
    fingerprint: String,
    rowid: i64,
    operation: String,
    revision: i64,
    created_at: f64,
}
#[derive(Deserialize)]
struct Current {
    rowid: i64,
    revision: Option<i64>,
}
#[derive(Deserialize)]
struct Fixture {
    owner: String,
    fingerprint: String,
    limit: i64,
    messages: Vec<Message>,
    hints: Vec<Hint>,
    current: Vec<Current>,
    expected_pending: Vec<i64>,
    expected_upserts: Vec<i64>,
    expected_reset: Vec<i64>,
    expected_nonupsert_candidates: Vec<i64>,
    expected_applied: usize,
    expected_deferred: usize,
}
fn fixture() -> Fixture {
    serde_json::from_str(include_str!(
        "../tests/fixtures/semantic_queue_reconcile.json"
    ))
    .unwrap()
}
fn metadata<'a>(f: &'a Fixture, h: &'a Hint) -> QueueHintMetadata<'a> {
    QueueHintMetadata {
        owner: &h.owner,
        fingerprint: &h.fingerprint,
        rowid: h.rowid,
        operation: &h.operation,
        revision: h.revision,
        created_at: h.created_at,
        live: f
            .messages
            .iter()
            .find(|m| m.owner == h.owner && m.rowid == h.rowid)
            .map(|m| LiveRowMetadata {
                owner: &m.owner,
                rowid: m.rowid,
                deleted: m.deleted,
                nonempty_body: m.body_kind != "blank",
            }),
    }
}
fn scoped(f: &Fixture) -> Vec<QueueHintMetadata<'_>> {
    f.hints
        .iter()
        .filter(|h| h.owner == f.owner && h.fingerprint == f.fingerprint)
        .map(|h| metadata(f, h))
        .collect()
}
fn current(f: &Fixture) -> Vec<CurrentHintRevision<'_>> {
    f.current
        .iter()
        .map(|c| CurrentHintRevision {
            owner: &f.owner,
            fingerprint: &f.fingerprint,
            rowid: c.rowid,
            revision: c.revision,
        })
        .collect()
}

#[test]
fn shared_legacy_bounded_queue_and_revision_dispositions() {
    let f = fixture();
    let rows = scoped(&f);
    let batch = plan_queue_batch(&f.owner, &f.fingerprint, f.limit, &rows).unwrap();
    assert_eq!(
        batch.pending().iter().map(|h| h.rowid).collect::<Vec<_>>(),
        f.expected_pending
    );
    assert_eq!(
        batch
            .pending()
            .iter()
            .filter(|h| h.eligibility == Eligibility::Upsert)
            .map(|h| h.rowid)
            .collect::<Vec<_>>(),
        f.expected_upserts
    );
    let observed = current(&f);
    let plan = plan_queue_reconciliation(&batch, &observed).unwrap();
    assert_eq!(
        plan.decisions
            .iter()
            .filter(|d| d.disposition == HintDisposition::DeferUnchangedUpsert)
            .map(|d| d.rowid)
            .collect::<Vec<_>>(),
        f.expected_reset
    );
    assert_eq!(
        plan.decisions
            .iter()
            .filter(|d| d.disposition == HintDisposition::UnchangedNonUpsertCandidate)
            .map(|d| d.rowid)
            .collect::<Vec<_>>(),
        f.expected_nonupsert_candidates
    );
    assert_eq!(
        plan.decisions
            .iter()
            .filter(|d| d.disposition == HintDisposition::LeaveChangedOrGone)
            .map(|d| d.rowid)
            .collect::<Vec<_>>(),
        vec![7, 9, 11]
    );
    assert_eq!(plan.applied_upserts, f.expected_applied);
    assert_eq!(plan.deferred_upserts, f.expected_deferred);
}

#[test]
fn fixed_limit_clamp_and_equal_time_rowid_order() {
    let rows: Vec<_> = (0..405)
        .rev()
        .map(|id| QueueHintMetadata {
            owner: "fixture-a",
            fingerprint: "namespace-a",
            rowid: id,
            operation: "delete",
            revision: 1,
            created_at: 0.0,
            live: None,
        })
        .collect();
    let low = plan_queue_batch("fixture-a", "namespace-a", 0, &rows).unwrap();
    assert_eq!(low.pending().len(), 1);
    assert_eq!(low.pending()[0].rowid, 0);
    let high = plan_queue_batch("fixture-a", "namespace-a", 1000, &rows).unwrap();
    assert_eq!(high.pending().len(), 400);
    assert_eq!(high.pending()[399].rowid, 399);
}

#[test]
fn foreign_or_duplicate_or_incomplete_facts_refused() {
    let f = fixture();
    let mut rows = scoped(&f);
    let batch = plan_queue_batch(&f.owner, &f.fingerprint, f.limit, &rows).unwrap();
    let observed = current(&f);
    assert_eq!(
        plan_queue_reconciliation(&batch, &observed[..observed.len() - 1]),
        Err(IncoherentQueueFacts)
    );
    let mut duplicate = observed.clone();
    duplicate.push(observed[0]);
    assert_eq!(
        plan_queue_reconciliation(&batch, &duplicate),
        Err(IncoherentQueueFacts)
    );
    let mut foreign = observed;
    foreign[0].owner = "fixture-b";
    assert_eq!(
        plan_queue_reconciliation(&batch, &foreign),
        Err(IncoherentQueueFacts)
    );
    rows.push(metadata(
        &f,
        f.hints.iter().find(|h| h.owner == "fixture-b").unwrap(),
    ));
    assert!(matches!(
        plan_queue_batch(&f.owner, &f.fingerprint, f.limit, &rows),
        Err(IncoherentQueueFacts)
    ));
}
