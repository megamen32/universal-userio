use super::*;

fn scope() -> SummaryMessageScope<'static> {
    SummaryMessageScope {
        owner: "fictional-owner",
        source: "local",
        message_id: "fictional-key",
        conversation_id: "fictional-chat",
        account_ref: "fictional-account",
    }
}
fn summary(through: i64) -> Option<ObservedSummary<'static>> {
    Some(ObservedSummary::Present {
        owner: scope().owner,
        conversation_id: scope().conversation_id,
        through_rowid: through,
    })
}
fn inserted(rowid: i64, time: f64) -> Option<InsertedMessageObservation<'static>> {
    Some(InsertedMessageObservation {
        scope: scope(),
        exact_insert_observed: true,
        rowid,
        received_at: time,
    })
}
fn timed(rowid: i64, time: f64) -> TimedFrontierRow<'static> {
    TimedFrontierRow {
        owner: scope().owner,
        conversation_id: scope().conversation_id,
        rowid,
        received_at: time,
    }
}
fn frontier<'a>(
    through: i64,
    rows: &'a [TimedFrontierRow<'static>],
) -> Option<CompleteFrontierObservation<'a>> {
    Some(CompleteFrontierObservation {
        owner: scope().owner,
        conversation_id: scope().conversation_id,
        through_rowid: through,
        complete: true,
        rows,
    })
}
#[test]
fn changed_message_ignores_anchor_but_requires_exact_current_row() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let change = MessageChangeObservation {
        scope: scope(),
        exact_current_row_verified: true,
        change_observed: true,
    };
    assert_eq!(
        propose_changed_message_invalidation(&owner, scope(), Some(change), summary(1)).unwrap(),
        SummaryInvalidationCandidate::MessageChanged
    );
    assert_eq!(
        propose_changed_message_invalidation(
            &owner,
            scope(),
            Some(MessageChangeObservation {
                change_observed: false,
                ..change
            }),
            None
        )
        .unwrap(),
        SummaryInvalidationCandidate::NoCandidate
    );
    assert_eq!(
        propose_changed_message_invalidation(
            &owner,
            scope(),
            Some(change),
            Some(ObservedSummary::Absent {
                owner: scope().owner,
                conversation_id: scope().conversation_id
            })
        )
        .unwrap(),
        SummaryInvalidationCandidate::NoCandidate
    );
    assert!(propose_changed_message_invalidation(
        &owner,
        scope(),
        Some(MessageChangeObservation {
            exact_current_row_verified: false,
            ..change
        }),
        summary(1)
    )
    .is_err());
    assert!(propose_changed_message_invalidation(&owner, scope(), Some(change), None).is_err());
}
#[test]
fn late_insert_boundary_rowid_and_time_exact_inclusive() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    for (rows, expected) in [
        (
            vec![timed(5, 9.0), timed(10, 12.0)],
            SummaryInvalidationCandidate::LateInsertOverlap,
        ),
        (
            vec![timed(5, 9.0), timed(10, 11.0)],
            SummaryInvalidationCandidate::NoCandidate,
        ),
        (
            vec![timed(5, 13.0), timed(10, 11.0)],
            SummaryInvalidationCandidate::LateInsertOverlap,
        ),
        (vec![], SummaryInvalidationCandidate::NoCandidate),
    ] {
        assert_eq!(
            propose_late_insert_invalidation(
                &owner,
                scope(),
                inserted(15, 12.0),
                summary(10),
                frontier(10, &rows)
            )
            .unwrap(),
            expected
        );
    }
    assert_eq!(
        propose_late_insert_invalidation(
            &owner,
            scope(),
            inserted(9, 12.0),
            summary(10),
            frontier(10, &[timed(9, 12.0)])
        )
        .unwrap(),
        SummaryInvalidationCandidate::LateInsertOverlap
    );
}
#[test]
fn missing_foreign_incomplete_duplicate_or_inconsistent_frontier_refuse() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    assert!(propose_late_insert_invalidation(&owner, scope(), None, summary(10), None).is_err());
    assert!(propose_late_insert_invalidation(
        &owner,
        scope(),
        inserted(15, 12.0),
        summary(10),
        None
    )
    .is_err());
    for rows in [
        vec![TimedFrontierRow {
            owner: "foreign",
            ..timed(1, 12.0)
        }],
        vec![TimedFrontierRow {
            conversation_id: "foreign",
            ..timed(1, 12.0)
        }],
        vec![timed(11, 12.0)],
        vec![timed(1, 12.0), timed(1, 12.0)],
        vec![timed(1, f64::NAN)],
    ] {
        assert!(propose_late_insert_invalidation(
            &owner,
            scope(),
            inserted(15, 12.0),
            summary(10),
            frontier(10, &rows)
        )
        .is_err());
    }
    assert!(propose_late_insert_invalidation(
        &owner,
        scope(),
        inserted(9, 12.0),
        summary(10),
        frontier(10, &[])
    )
    .is_err());
    assert!(propose_late_insert_invalidation(
        &owner,
        scope(),
        inserted(9, 12.0),
        summary(10),
        frontier(10, &[timed(9, 11.0)])
    )
    .is_err());
    let f = frontier(10, &[]).unwrap();
    assert!(propose_late_insert_invalidation(
        &owner,
        scope(),
        inserted(15, 12.0),
        summary(10),
        Some(CompleteFrontierObservation {
            complete: false,
            ..f
        })
    )
    .is_err());
    assert!(propose_late_insert_invalidation(
        &owner,
        scope(),
        inserted(15, 12.0),
        summary(10),
        frontier(9, &[])
    )
    .is_err());
}
