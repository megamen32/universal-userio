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
fn observation(
    rowid: i64,
    prior: u64,
    existing: ObservedExistingState<'static>,
) -> TransitionObservation<'static> {
    TransitionObservation {
        owner: O,
        fingerprint: F,
        rowid,
        current_source_matches: true,
        prior_ack: (prior > 0).then_some(PriorAcknowledgedPrefix {
            owner: O,
            fingerprint: F,
            rowid,
            source_matches: true,
            chunks: prior,
        }),
        comparison: Some(StateComparison {
            owner: O,
            fingerprint: F,
            rowid,
            existing,
        }),
    }
}
fn equal_state(state: &'static str, chunks: u64) -> ObservedExistingState<'static> {
    ObservedExistingState::Present {
        conversation_matches: true,
        message_matches: true,
        source_matches: true,
        chunks,
        state,
        error_matches: true,
    }
}
#[test]
fn full_ack_exact_match_is_noop_otherwise_candidate() {
    let rows = [fact(1, 2, 1, 1, 0)];
    let exact = observation(1, 1, equal_state("indexed", 2));
    assert_eq!(
        propose_state_decisions(O, F, ObservedStop::Exhausted, &rows, &[exact]).unwrap()[0]
            .decision,
        StateDecision::AlreadyEqual {
            state: CandidateState::Indexed,
            chunks: 2
        }
    );
    for existing in [
        ObservedExistingState::Absent,
        equal_state("partial", 2),
        equal_state("indexed", 1),
        ObservedExistingState::Present {
            conversation_matches: false,
            message_matches: true,
            source_matches: true,
            chunks: 2,
            state: "indexed",
            error_matches: true,
        },
        ObservedExistingState::Present {
            conversation_matches: true,
            message_matches: false,
            source_matches: true,
            chunks: 2,
            state: "indexed",
            error_matches: true,
        },
        ObservedExistingState::Present {
            conversation_matches: true,
            message_matches: true,
            source_matches: false,
            chunks: 2,
            state: "indexed",
            error_matches: true,
        },
        ObservedExistingState::Present {
            conversation_matches: true,
            message_matches: true,
            source_matches: true,
            chunks: 2,
            state: "indexed",
            error_matches: false,
        },
    ] {
        assert_eq!(
            propose_state_decisions(
                O,
                F,
                ObservedStop::Exhausted,
                &rows,
                &[observation(1, 1, existing)]
            )
            .unwrap()[0]
                .decision,
            StateDecision::Candidate {
                state: CandidateState::Indexed,
                chunks: 2
            }
        );
    }
}
#[test]
fn partial_and_failed_candidates_preserve_observed_count() {
    let row = [fact(1, 10, 0, 8, 0)];
    assert_eq!(
        propose_state_decisions(
            O,
            F,
            ObservedStop::Deadline,
            &row,
            &[observation(1, 0, ObservedExistingState::Absent)]
        )
        .unwrap()[0]
            .decision,
        StateDecision::Candidate {
            state: CandidateState::Partial,
            chunks: 8
        }
    );
    let row = [fact(1, 10, 0, 8, 2)];
    assert_eq!(
        propose_state_decisions(
            O,
            F,
            ObservedStop::FailedBatch,
            &row,
            &[observation(1, 0, ObservedExistingState::Absent)]
        )
        .unwrap()[0]
            .decision,
        StateDecision::Candidate {
            state: CandidateState::Error,
            chunks: 8
        }
    );
}
#[test]
fn prior_only_incomplete_historical_indexed_is_never_candidate() {
    let row = [fact(1, 10, 2, 0, 0)];
    let observed = TransitionObservation {
        comparison: None,
        ..observation(1, 2, ObservedExistingState::Absent)
    };
    assert_eq!(
        propose_state_decisions(O, F, ObservedStop::Deadline, &row, &[observed]).unwrap()[0]
            .decision,
        StateDecision::WithheldIncomplete
    );
    let row = [fact(1, 10, 0, 0, 0)];
    assert_eq!(
        propose_state_decisions(
            O,
            F,
            ObservedStop::Deadline,
            &row,
            &[observation(1, 0, ObservedExistingState::Absent)]
        )
        .unwrap()[0]
            .decision,
        StateDecision::Untouched
    );
}
#[test]
fn refuses_missing_or_foreign_observations_and_prior_ack() {
    let row = [fact(1, 2, 1, 1, 0)];
    let observed = observation(1, 1, ObservedExistingState::Absent);
    for changed in [
        TransitionObservation {
            current_source_matches: false,
            ..observed
        },
        TransitionObservation {
            owner: "foreign",
            ..observed
        },
        TransitionObservation {
            fingerprint: "foreign",
            ..observed
        },
        TransitionObservation {
            rowid: 2,
            ..observed
        },
        TransitionObservation {
            prior_ack: None,
            ..observed
        },
        TransitionObservation {
            comparison: None,
            ..observed
        },
        TransitionObservation {
            prior_ack: Some(PriorAcknowledgedPrefix {
                chunks: 0,
                ..observed.prior_ack.unwrap()
            }),
            ..observed
        },
        TransitionObservation {
            comparison: Some(StateComparison {
                owner: "foreign",
                ..observed.comparison.unwrap()
            }),
            ..observed
        },
    ] {
        assert!(propose_state_decisions(O, F, ObservedStop::Exhausted, &row, &[changed]).is_err());
    }
    assert!(propose_state_decisions(O, F, ObservedStop::Exhausted, &row, &[]).is_err());
}
