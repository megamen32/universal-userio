use super::*;

fn scope(source: &'static str) -> MessageMergeScope<'static> {
    MessageMergeScope {
        owner: "fictional-owner",
        source,
        message_id: "fictional-key",
        conversation_id: "fictional-chat",
        account_ref: "fictional-account",
    }
}
fn old(s: MessageMergeScope<'static>) -> PriorMetadata<'static> {
    PriorMetadata {
        scope: s,
        values: MessageMetadata {
            direction: "incoming",
            received_at: 10.0,
            provider_read: Some(true),
            sender_is_bot: false,
            edited_at: Some(12.0),
            provider_reply_to: Some("old-reply"),
            provider_thread_id: Some("old-thread"),
        },
    }
}
fn incoming(s: MessageMergeScope<'static>) -> IncomingMetadata<'static> {
    IncomingMetadata {
        scope: s,
        direction: "incoming",
        received_at: 10.0,
        provider_read: Some(false),
        sender_is_bot: false,
        edited_at: Some(0.0),
        provider_reply_to: "incoming-reply",
        provider_thread_id: "incoming-thread",
        reconciliation: false,
    }
}
#[test]
fn sticky_read_and_existing_reply_thread_even_if_no_update_but_timing_invalidation() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let s = scope("local");
    assert_eq!(
        propose_ordinary_metadata_merge(&owner, incoming(s), Some(old(s))).unwrap(),
        OrdinaryMetadataProposal {
            update: MetadataUpdateCandidate::Unchanged,
            summary: SummaryComparison::MetadataChanged
        }
    );
    assert_eq!(
        propose_ordinary_metadata_merge(
            &owner,
            IncomingMetadata {
                edited_at: Some(12.0),
                ..incoming(s)
            },
            Some(old(s))
        )
        .unwrap(),
        OrdinaryMetadataProposal {
            update: MetadataUpdateCandidate::Unchanged,
            summary: SummaryComparison::NoMetadataChange
        }
    );
}
#[test]
fn incoming_ordinary_values_and_nullable_provider_metadata_merge() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let s = scope("local");
    let prior = PriorMetadata {
        values: MessageMetadata {
            provider_read: None,
            provider_reply_to: Some(""),
            provider_thread_id: None,
            ..old(s).values
        },
        ..old(s)
    };
    let input = IncomingMetadata {
        direction: "outgoing",
        received_at: 14.0,
        provider_read: Some(false),
        sender_is_bot: true,
        edited_at: Some(16.0),
        ..incoming(s)
    };
    assert_eq!(
        propose_ordinary_metadata_merge(&owner, input, Some(prior)).unwrap(),
        OrdinaryMetadataProposal {
            update: MetadataUpdateCandidate::Proposed(MessageMetadata {
                direction: "outgoing",
                received_at: 14.0,
                provider_read: Some(false),
                sender_is_bot: true,
                edited_at: Some(16.0),
                provider_reply_to: Some("incoming-reply"),
                provider_thread_id: Some("incoming-thread")
            }),
            summary: SummaryComparison::MetadataChanged
        }
    );
    let prior = PriorMetadata {
        values: MessageMetadata {
            provider_read: Some(false),
            ..old(s).values
        },
        ..old(s)
    };
    assert_eq!(
        propose_ordinary_metadata_merge(
            &owner,
            IncomingMetadata {
                provider_read: None,
                edited_at: Some(12.0),
                ..incoming(s)
            },
            Some(prior)
        )
        .unwrap()
        .update,
        MetadataUpdateCandidate::Unchanged
    );
}
#[test]
fn sms_body_and_telegram_edit_paths_are_not_faked() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let s = scope("sms");
    assert_eq!(
        propose_ordinary_metadata_merge(
            &owner,
            IncomingMetadata {
                reconciliation: true,
                edited_at: Some(12.0),
                ..incoming(s)
            },
            Some(old(s))
        )
        .unwrap()
        .summary,
        SummaryComparison::RequiresSmsBodyComparison
    );
    let s = scope("telegram");
    assert_eq!(
        propose_ordinary_metadata_merge(
            &owner,
            IncomingMetadata {
                reconciliation: true,
                ..incoming(s)
            },
            Some(old(s))
        ),
        Err(MetadataMergeError::RequiresTelegramEditClock)
    );
}
#[test]
fn refuses_missing_foreign_source_account_conversation_or_malformed_metadata() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let s = scope("local");
    assert_eq!(
        propose_ordinary_metadata_merge(&owner, incoming(s), None),
        Err(MetadataMergeError::MissingPriorObservation)
    );
    for wrong in [
        MessageMergeScope {
            owner: "foreign",
            ..s
        },
        MessageMergeScope {
            source: "other",
            ..s
        },
        MessageMergeScope {
            message_id: "different",
            ..s
        },
        MessageMergeScope {
            conversation_id: "different",
            ..s
        },
        MessageMergeScope {
            account_ref: "different",
            ..s
        },
    ] {
        assert_eq!(
            propose_ordinary_metadata_merge(&owner, incoming(s), Some(old(wrong))),
            Err(MetadataMergeError::IncoherentObservation)
        );
    }
    assert!(propose_ordinary_metadata_merge(
        &owner,
        IncomingMetadata {
            received_at: f64::NAN,
            ..incoming(s)
        },
        Some(old(s))
    )
    .is_err());
    assert!(propose_ordinary_metadata_merge(
        &owner,
        IncomingMetadata {
            direction: "bad",
            ..incoming(s)
        },
        Some(old(s))
    )
    .is_err());
}
