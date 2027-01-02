use super::*;

const OWNER: &str = "fictional-owner";
const FP: &str = "fictional-fingerprint";
const MATCH: ObservedIndexState<'static> = ObservedIndexState::Present {
    state: "indexed",
    identity_matches: true,
};

fn row(rowid: i64) -> ScopedInputRow<'static> {
    ScopedInputRow {
        owner: OWNER,
        rowid,
    }
}
fn state(rowid: i64, state: ObservedIndexState<'static>) -> ScopedStateObservation<'static> {
    ScopedStateObservation {
        owner: OWNER,
        fingerprint: FP,
        rowid,
        state,
    }
}
fn old(value: Option<i64>) -> Option<ObservedCheckpoint<'static>> {
    Some(ObservedCheckpoint {
        owner: OWNER,
        fingerprint: FP,
        value,
    })
}
fn candidate(
    checkpoint: Option<i64>,
    ids: &[i64],
    observations: &[ScopedStateObservation<'_>],
) -> CheckpointCandidate {
    let rows: Vec<_> = ids.iter().map(|id| row(*id)).collect();
    checkpoint_candidate(true, OWNER, FP, old(checkpoint), &rows, observations)
        .unwrap()
        .unwrap()
}

#[test]
fn stops_at_first_absence_even_with_non_sorted_later_rows() {
    assert_eq!(
        candidate(
            Some(10),
            &[13, 11, 99],
            &[state(13, MATCH), state(11, ObservedIndexState::Absent)]
        ),
        CheckpointCandidate {
            frontier: 13,
            matched_prefix: 1
        }
    );
}
#[test]
fn exact_state_and_identity_match_required() {
    for mismatch in [
        ObservedIndexState::Present {
            state: "partial",
            identity_matches: true,
        },
        ObservedIndexState::Present {
            state: "indexed",
            identity_matches: false,
        },
        ObservedIndexState::Present {
            state: "INDEXED",
            identity_matches: true,
        },
    ] {
        assert_eq!(
            candidate(Some(2), &[7, 9], &[state(7, mismatch)]),
            CheckpointCandidate {
                frontier: 2,
                matched_prefix: 0
            }
        );
    }
}
#[test]
fn all_matching_rows_keep_max_and_absent_checkpoint_defaults_zero() {
    assert_eq!(
        candidate(
            Some(10),
            &[7, 12, 8],
            &[state(7, MATCH), state(12, MATCH), state(8, MATCH)]
        ),
        CheckpointCandidate {
            frontier: 12,
            matched_prefix: 3
        }
    );
    assert_eq!(
        candidate(None, &[], &[]),
        CheckpointCandidate {
            frontier: 0,
            matched_prefix: 0
        }
    );
    assert_eq!(
        candidate(Some(50), &[7], &[state(7, MATCH)]),
        CheckpointCandidate {
            frontier: 50,
            matched_prefix: 1
        }
    );
}
#[test]
fn disabled_advance_does_not_require_observations() {
    assert_eq!(
        checkpoint_candidate(false, OWNER, FP, None, &[row(1)], &[]),
        Ok(None)
    );
}
#[test]
fn rejects_missing_foreign_duplicate_or_post_miss_observations() {
    let r = [row(3), row(4)];
    fn check(
        rows: &[ScopedInputRow<'_>],
        observations: &[ScopedStateObservation<'_>],
    ) -> Result<Option<CheckpointCandidate>, IncoherentCheckpointFacts> {
        checkpoint_candidate(true, OWNER, FP, old(Some(1)), rows, observations)
    }
    assert!(check(&r, &[state(3, MATCH)]).is_err());
    assert!(check(&r, &[state(4, MATCH), state(3, MATCH)]).is_err());
    assert!(check(
        &r,
        &[ScopedStateObservation {
            owner: "foreign",
            ..state(3, MATCH)
        }]
    )
    .is_err());
    assert!(check(
        &r,
        &[ScopedStateObservation {
            fingerprint: "foreign",
            ..state(3, MATCH)
        }]
    )
    .is_err());
    assert!(check(&r, &[state(3, ObservedIndexState::Absent), state(4, MATCH)]).is_err());
    assert!(check(&[row(3), row(3)], &[state(3, MATCH), state(3, MATCH)]).is_err());
    assert!(check(
        &[ScopedInputRow {
            owner: "foreign",
            rowid: 3
        }],
        &[state(3, MATCH)]
    )
    .is_err());
    assert!(checkpoint_candidate(true, OWNER, FP, None, &[], &[]).is_err());
}
