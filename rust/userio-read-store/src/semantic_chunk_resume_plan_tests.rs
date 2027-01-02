use super::*;

const O: &str = "fictional-owner";
const F: &str = "fictional-fingerprint";
fn fact(
    rowid: i64,
    total: u64,
    state: ObservedPriorState<'static>,
    ack: Option<u64>,
) -> RowResumeFacts<'static> {
    RowResumeFacts {
        owner: O,
        fingerprint: F,
        rowid,
        total,
        prior: Some(ScopedPriorState {
            owner: O,
            fingerprint: F,
            rowid,
            state,
        }),
        acknowledged: ack.map(|chunks| PriorAcknowledgedPrefix {
            owner: O,
            fingerprint: F,
            rowid,
            source_matches: true,
            chunks,
        }),
    }
}
fn partial(chunks: Option<i64>, source_matches: bool) -> ObservedPriorState<'static> {
    ObservedPriorState::Present {
        state: "partial",
        source_matches,
        chunks,
    }
}
#[test]
fn ordered_ranges_clamp_and_keep_full_resume_without_positive_success() {
    let rows = [
        fact(18, 5, partial(Some(2), true), Some(2)),
        fact(4, 3, partial(Some(9), true), Some(3)),
        fact(11, 5, partial(Some(3), false), None),
    ];
    let plan = plan_remaining_ranges(O, F, &rows).unwrap();
    assert_eq!(
        plan,
        ResumePlan {
            rows: vec![
                ChunkRange {
                    rowid: 18,
                    prior_acknowledged: 2,
                    remaining: 2..5
                },
                ChunkRange {
                    rowid: 4,
                    prior_acknowledged: 3,
                    remaining: 3..3
                },
                ChunkRange {
                    rowid: 11,
                    prior_acknowledged: 0,
                    remaining: 0..5
                }
            ],
            remaining_chunks: 8
        }
    );
}
#[test]
fn missing_nonpartial_null_negative_and_zero_total() {
    let rows = [
        RowResumeFacts {
            prior: None,
            ..fact(7, 0, ObservedPriorState::Absent, None)
        },
        fact(6, 2, ObservedPriorState::Absent, None),
        fact(
            5,
            2,
            ObservedPriorState::Present {
                state: "indexed",
                source_matches: true,
                chunks: Some(2),
            },
            None,
        ),
        fact(4, 2, partial(None, true), None),
        fact(3, 2, partial(Some(-5), true), None),
    ];
    let plan = plan_remaining_ranges(O, F, &rows).unwrap();
    assert_eq!(
        plan.rows.iter().map(|r| r.rowid).collect::<Vec<_>>(),
        vec![6, 5, 4, 3]
    );
    assert!(plan
        .rows
        .iter()
        .all(|r| r.remaining == (0..2) && r.prior_acknowledged == 0));
    assert_eq!(plan.remaining_chunks, 8);
}
#[test]
fn positive_skip_needs_exact_verified_current_prefix() {
    let good = fact(1, 5, partial(Some(2), true), Some(2));
    assert!(plan_remaining_ranges(O, F, &[good]).is_ok());
    assert!(plan_remaining_ranges(
        O,
        F,
        &[RowResumeFacts {
            acknowledged: None,
            ..good
        }]
    )
    .is_err());
    for ack in [
        PriorAcknowledgedPrefix {
            source_matches: false,
            ..good.acknowledged.unwrap()
        },
        PriorAcknowledgedPrefix {
            owner: "foreign",
            ..good.acknowledged.unwrap()
        },
        PriorAcknowledgedPrefix {
            fingerprint: "foreign",
            ..good.acknowledged.unwrap()
        },
        PriorAcknowledgedPrefix {
            rowid: 9,
            ..good.acknowledged.unwrap()
        },
        PriorAcknowledgedPrefix {
            chunks: 1,
            ..good.acknowledged.unwrap()
        },
        PriorAcknowledgedPrefix {
            chunks: 3,
            ..good.acknowledged.unwrap()
        },
    ] {
        assert!(plan_remaining_ranges(
            O,
            F,
            &[RowResumeFacts {
                acknowledged: Some(ack),
                ..good
            }]
        )
        .is_err());
    }
}
#[test]
fn refuses_missing_foreign_duplicate_or_overflowed_facts() {
    let row = fact(1, 5, ObservedPriorState::Absent, None);
    assert!(plan_remaining_ranges(O, F, &[RowResumeFacts { prior: None, ..row }]).is_err());
    assert!(plan_remaining_ranges(
        O,
        F,
        &[RowResumeFacts {
            owner: "foreign",
            ..row
        }]
    )
    .is_err());
    assert!(plan_remaining_ranges(
        O,
        F,
        &[RowResumeFacts {
            prior: Some(ScopedPriorState {
                fingerprint: "foreign",
                ..row.prior.unwrap()
            }),
            ..row
        }]
    )
    .is_err());
    assert!(plan_remaining_ranges(O, F, &[row, row]).is_err());
    assert!(plan_remaining_ranges(
        O,
        F,
        &[
            fact(1, u64::MAX, ObservedPriorState::Absent, None),
            fact(2, 1, ObservedPriorState::Absent, None)
        ]
    )
    .is_err());
}
