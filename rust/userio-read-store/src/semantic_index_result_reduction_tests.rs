use super::*;

const O: &str = "fictional-owner";
const F: &str = "fictional-fingerprint";
fn fact(rowid: i64, total: u64, prior: u64, ack: u64, failed: u64) -> RowChunkFacts<'static> {
    RowChunkFacts {
        owner: O,
        fingerprint: F,
        rowid,
        planned_total: total,
        prior_chunks: prior,
        acknowledged_chunks: ack,
        failed_batch_chunks: failed,
    }
}
fn reduce(stop: ObservedStop, rows: &[RowChunkFacts<'_>]) -> LegacyIndexResult {
    reduce_index_result(O, F, stop, rows).unwrap()
}

#[test]
fn failure_precedes_partial_and_counts_failed_rows_not_chunks() {
    let result = reduce(
        ObservedStop::FailedBatch,
        &[
            fact(12, 4, 0, 4, 0),
            fact(7, 9, 0, 4, 5),
            fact(15, 5, 0, 0, 3),
        ],
    );
    assert_eq!(
        (
            result.indexed,
            result.chunks,
            result.failed,
            result.partial,
            result.complete_through,
            result.stopped
        ),
        (1, 8, 2, 0, 12, true)
    );
    assert_eq!(
        result.rows[1].legacy_disposition,
        LegacyRowDisposition::Error
    );
    assert_eq!(result.rows[1].observed_chunks, 4);
    assert_eq!(result.rows[2].observed_chunks, 0);
}
#[test]
fn deadline_partial_and_prior_only_legacy_quirk_are_distinct() {
    let result = reduce(
        ObservedStop::Deadline,
        &[
            fact(9, 10, 0, 8, 0),
            fact(15, 6, 2, 0, 0),
            fact(6, 1, 0, 0, 0),
        ],
    );
    assert_eq!(
        (
            result.indexed,
            result.chunks,
            result.failed,
            result.partial,
            result.complete_through,
            result.stopped
        ),
        (1, 8, 0, 1, 15, true)
    );
    assert_eq!(
        result.rows[0].legacy_disposition,
        LegacyRowDisposition::Partial
    );
    assert_eq!(
        result.rows[1].legacy_disposition,
        LegacyRowDisposition::Indexed
    );
    assert_eq!(result.rows[1].observed_chunks, 2);
    assert_eq!(
        result.rows[2].legacy_disposition,
        LegacyRowDisposition::Untouched
    );
}
#[test]
fn exhausted_preserves_existing_progress_and_non_monotonic_order() {
    let result = reduce(
        ObservedStop::Exhausted,
        &[
            fact(12, 5, 2, 3, 0),
            fact(7, 4, 4, 0, 0),
            fact(20, 0, 0, 0, 0),
        ],
    );
    assert_eq!(
        (
            result.indexed,
            result.chunks,
            result.failed,
            result.partial,
            result.complete_through,
            result.stopped
        ),
        (2, 3, 0, 0, 12, false)
    );
    assert_eq!(
        result.rows.iter().map(|r| r.rowid).collect::<Vec<_>>(),
        vec![12, 7, 20]
    );
    assert_eq!(reduce(ObservedStop::Exhausted, &[]).indexed, 0);
}
#[test]
fn rejects_impossible_foreign_noncontiguous_or_unconfirmed_observations() {
    fn check(
        stop: ObservedStop,
        rows: &[RowChunkFacts<'_>],
    ) -> Result<LegacyIndexResult, IncoherentChunkFacts> {
        reduce_index_result(O, F, stop, rows)
    }
    assert!(check(ObservedStop::Exhausted, &[fact(1, 9, 0, 8, 0)]).is_err());
    assert!(check(ObservedStop::Deadline, &[fact(1, 9, 0, 7, 0)]).is_err());
    assert!(check(ObservedStop::Deadline, &[fact(1, 1, 0, 1, 0)]).is_err());
    assert!(check(ObservedStop::FailedBatch, &[fact(1, 9, 0, 0, 7)]).is_err());
    assert!(check(
        ObservedStop::FailedBatch,
        &[fact(1, 1, 0, 0, 0), fact(2, 8, 0, 0, 8)]
    )
    .is_err());
    assert!(check(
        ObservedStop::Deadline,
        &[fact(1, 1, 0, 0, 0), fact(2, 8, 0, 8, 0)]
    )
    .is_err());
    assert!(check(ObservedStop::Exhausted, &[fact(1, 1, 2, 0, 0)]).is_err());
    assert!(check(
        ObservedStop::Exhausted,
        &[RowChunkFacts {
            owner: "foreign",
            ..fact(1, 1, 0, 1, 0)
        }]
    )
    .is_err());
    assert!(check(
        ObservedStop::Exhausted,
        &[fact(1, 1, 0, 1, 0), fact(1, 1, 0, 1, 0)]
    )
    .is_err());
}
