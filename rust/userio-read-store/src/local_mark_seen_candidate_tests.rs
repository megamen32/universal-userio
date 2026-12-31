use super::*;

fn owner() -> AdmittedOwner<'static> {
    AdmittedOwner::from_admission("fictional-owner").unwrap()
}
fn selection() -> MarkSeenSelection<'static> {
    MarkSeenSelection {
        source: "local",
        message_id: "fictional-message",
        expected_conversation: Some("fictional-chat"),
    }
}
fn observed(row: ObservedSeenRow<'static>) -> Option<MarkSeenObservation<'static>> {
    Some(MarkSeenObservation {
        owner: "fictional-owner",
        source: "local",
        message_id: "fictional-message",
        row,
    })
}
#[test]
fn absent_already_seen_and_candidate_are_distinct() {
    assert_eq!(
        propose_mark_seen(
            &owner(),
            selection(),
            observed(ObservedSeenRow::Absent),
            17.5
        )
        .unwrap(),
        MarkSeenCandidate::KnownAbsent
    );
    for (seen, expected) in [
        (true, MarkSeenCandidate::AlreadySeen),
        (
            false,
            MarkSeenCandidate::SetSeenCandidate { observed_now: 17.5 },
        ),
    ] {
        assert_eq!(
            propose_mark_seen(
                &owner(),
                selection(),
                observed(ObservedSeenRow::Present {
                    conversation_id: "fictional-chat",
                    seen
                }),
                17.5
            )
            .unwrap(),
            expected
        );
    }
}
#[test]
fn exact_legacy_owner_source_key_does_not_invent_conversation_filter() {
    let no_chat = MarkSeenSelection {
        expected_conversation: None,
        ..selection()
    };
    assert_eq!(
        propose_mark_seen(
            &owner(),
            no_chat,
            observed(ObservedSeenRow::Present {
                conversation_id: "other-observed-chat",
                seen: false
            }),
            17.5
        )
        .unwrap(),
        MarkSeenCandidate::SetSeenCandidate { observed_now: 17.5 }
    );
    assert_eq!(
        propose_mark_seen(
            &owner(),
            selection(),
            observed(ObservedSeenRow::Present {
                conversation_id: "other-observed-chat",
                seen: false
            }),
            17.5
        ),
        Err(MarkSeenFactsError::IncoherentObservation)
    );
}
#[test]
fn missing_foreign_mismatch_and_invalid_now_refuse() {
    let good = observed(ObservedSeenRow::Present {
        conversation_id: "fictional-chat",
        seen: false,
    })
    .unwrap();
    assert_eq!(
        propose_mark_seen(&owner(), selection(), None, 17.5),
        Err(MarkSeenFactsError::MissingObservation)
    );
    for wrong in [
        MarkSeenObservation {
            owner: "foreign",
            ..good
        },
        MarkSeenObservation {
            source: "other",
            ..good
        },
        MarkSeenObservation {
            message_id: "other",
            ..good
        },
        MarkSeenObservation {
            row: ObservedSeenRow::Present {
                conversation_id: "",
                seen: false,
            },
            ..good
        },
    ] {
        assert_eq!(
            propose_mark_seen(&owner(), selection(), Some(wrong), 17.5),
            Err(MarkSeenFactsError::IncoherentObservation)
        );
    }
    assert!(propose_mark_seen(&owner(), selection(), Some(good), f64::NAN).is_err());
}
