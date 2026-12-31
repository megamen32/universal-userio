use super::*;

fn scope() -> ConversationRefreshScope<'static> {
    ConversationRefreshScope {
        owner: "fictional-owner",
        source: "local",
        account_ref: "fictional-account",
        conversation_id: "fictional-chat",
        message_id: "fictional-key",
    }
}
fn outcome(outcome: ObservedMessageOutcome) -> Option<MessageRefreshObservation<'static>> {
    Some(MessageRefreshObservation {
        scope: scope(),
        outcome,
        attachment_stages_observed: true,
    })
}
fn sender(comparison: SenderComparison) -> Option<ConversationSenderObservation<'static>> {
    Some(ConversationSenderObservation {
        scope: scope(),
        comparison,
    })
}
#[test]
fn observed_insert_refreshes_exact_captured_time_sender_independently() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    assert_eq!(
        propose_conversation_refresh(
            &owner,
            scope(),
            outcome(ObservedMessageOutcome::Inserted),
            sender(SenderComparison::Different),
            17.5
        )
        .unwrap(),
        ConversationRefreshProposal {
            replace_sender_label: true,
            updated_at_candidate: Some(17.5),
            replay_body_summary_change: false
        }
    );
    assert_eq!(
        propose_conversation_refresh(
            &owner,
            scope(),
            outcome(ObservedMessageOutcome::Inserted),
            sender(SenderComparison::Equal),
            3.0
        )
        .unwrap()
        .updated_at_candidate,
        Some(3.0)
    );
}
#[test]
fn replay_refreshes_time_only_for_confirmed_body_change() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    assert_eq!(
        propose_conversation_refresh(
            &owner,
            scope(),
            outcome(ObservedMessageOutcome::Replay(
                ObservedBodyRefresh::Unchanged
            )),
            sender(SenderComparison::Different),
            17.5
        )
        .unwrap(),
        ConversationRefreshProposal {
            replace_sender_label: true,
            updated_at_candidate: None,
            replay_body_summary_change: false
        }
    );
    assert_eq!(
        propose_conversation_refresh(
            &owner,
            scope(),
            outcome(ObservedMessageOutcome::Replay(
                ObservedBodyRefresh::ChangeVerified
            )),
            sender(SenderComparison::Equal),
            17.5
        )
        .unwrap(),
        ConversationRefreshProposal {
            replace_sender_label: false,
            updated_at_candidate: Some(17.5),
            replay_body_summary_change: true
        }
    );
}
#[test]
fn missing_conflict_unverified_or_foreign_refuse() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let ok = outcome(ObservedMessageOutcome::Inserted).unwrap();
    assert_eq!(
        propose_conversation_refresh(&owner, scope(), None, sender(SenderComparison::Equal), 17.5),
        Err(RefreshFactsError::MissingObservation)
    );
    assert_eq!(
        propose_conversation_refresh(
            &owner,
            scope(),
            Some(ok),
            sender(SenderComparison::MissingRow),
            17.5
        ),
        Err(RefreshFactsError::MissingConversation)
    );
    assert_eq!(
        propose_conversation_refresh(
            &owner,
            scope(),
            outcome(ObservedMessageOutcome::Replay(
                ObservedBodyRefresh::Unavailable
            )),
            sender(SenderComparison::Equal),
            17.5
        ),
        Err(RefreshFactsError::UnavailableBodyComparison)
    );
    assert!(propose_conversation_refresh(
        &owner,
        scope(),
        outcome(ObservedMessageOutcome::ConflictingKey),
        sender(SenderComparison::Equal),
        17.5
    )
    .is_err());
    assert!(propose_conversation_refresh(
        &owner,
        scope(),
        Some(MessageRefreshObservation {
            attachment_stages_observed: false,
            ..ok
        }),
        sender(SenderComparison::Equal),
        17.5
    )
    .is_err());
    for wrong in [
        ConversationRefreshScope {
            owner: "foreign",
            ..scope()
        },
        ConversationRefreshScope {
            source: "other",
            ..scope()
        },
        ConversationRefreshScope {
            account_ref: "other",
            ..scope()
        },
        ConversationRefreshScope {
            conversation_id: "other",
            ..scope()
        },
        ConversationRefreshScope {
            message_id: "other",
            ..scope()
        },
    ] {
        assert!(propose_conversation_refresh(
            &owner,
            scope(),
            Some(MessageRefreshObservation { scope: wrong, ..ok }),
            sender(SenderComparison::Equal),
            17.5
        )
        .is_err());
    }
    assert!(propose_conversation_refresh(
        &owner,
        scope(),
        Some(ok),
        sender(SenderComparison::Equal),
        f64::NAN
    )
    .is_err());
}
