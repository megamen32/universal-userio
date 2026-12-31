use super::*;
use crate::attachment_upsert_source::{
    prepare_attachment, AttachmentDefaultLexemes, AttachmentScope, OpaqueFieldEquality,
};

fn scope() -> MaxMessageScope<'static> {
    MaxMessageScope {
        owner: "fictional-owner",
        source: "max",
        message_id: "fictional-key",
        conversation_id: "fictional-chat",
    }
}
fn attachment_scope(idx: i64) -> AttachmentScope<'static> {
    let s = scope();
    AttachmentScope {
        owner: s.owner,
        source: s.source,
        message_id: s.message_id,
        conversation_id: s.conversation_id,
        idx,
    }
}
fn prepared(owner: &AdmittedOwner<'_>, idx: i64) -> PreparedAttachment<'static> {
    prepare_attachment(
        owner,
        attachment_scope(idx),
        AttachmentDefaultLexemes {
            kind: None,
            content_type: None,
            filename: Some("fictional-filename"),
            size: None,
        },
    )
    .unwrap()
}
fn observation(idx: i64, present: bool, changed: bool) -> AttachmentObservation<'static> {
    let existing = if present {
        ObservedAttachment::Present {
            kind: "doc",
            content_type: "application/octet-stream",
            filename: "fictional-filename",
            size: None,
            opaque_equal: Some(OpaqueFieldEquality {
                src: !changed,
                attachment_id: true,
                provider_ref: true,
                transcript: true,
                transcription_status: true,
                transcription_model: true,
                provider_media_id: true,
            }),
        }
    } else {
        ObservedAttachment::Absent
    };
    AttachmentObservation {
        scope: attachment_scope(idx),
        exact_parent_verified: true,
        existing,
    }
}
fn prior(indices: &[i64]) -> CompletePriorOrdinals<'_> {
    CompletePriorOrdinals {
        scope: scope(),
        complete: true,
        exact_parent_verified: true,
        indices,
    }
}
fn receipt(idx: i64, effect: ObservedOrdinalEffect) -> OrdinalEffectObservation<'static> {
    OrdinalEffectObservation {
        scope: scope(),
        idx,
        exact_intended_state_verified: true,
        effect,
    }
}

#[test]
fn ordered_proposals_then_sorted_stale_only_after_exact_receipts() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let input = [
        prepared(&owner, 4),
        prepared(&owner, 2),
        prepared(&owner, 5),
    ];
    let observations = [
        observation(4, true, true),
        observation(2, true, false),
        observation(5, false, false),
    ];
    let plan = plan_max_attachment_sequence(
        &owner,
        scope(),
        Some(prior(&[9, 4, 2, 1])),
        &input,
        &observations,
    )
    .unwrap();
    assert_eq!(
        plan.ordered_upserts()
            .iter()
            .map(|p| p.idx)
            .collect::<Vec<_>>(),
        vec![4, 2, 5]
    );
    assert_eq!(
        plan.ordered_upserts()[0].action,
        AttachmentProposal::ReplacementRequiresCompleteSnapshot {
            summary_invalidation_candidate: true
        }
    );
    assert_eq!(
        plan.stale_after_observed_upserts(None),
        Err(MaxOrdinalError::MissingUpsertObservations)
    );
    let receipts = [
        receipt(4, ObservedOrdinalEffect::ReplacedWithCompleteSnapshot),
        receipt(2, ObservedOrdinalEffect::Unchanged),
        receipt(5, ObservedOrdinalEffect::Inserted),
    ];
    assert_eq!(
        plan.stale_after_observed_upserts(Some(&receipts)).unwrap(),
        StaleOrdinalCandidates(vec![1, 9])
    );
}
#[test]
fn empty_complete_incoming_and_empty_prior() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let plan =
        plan_max_attachment_sequence(&owner, scope(), Some(prior(&[3, 1])), &[], &[]).unwrap();
    assert_eq!(
        plan.stale_after_observed_upserts(Some(&[])).unwrap(),
        StaleOrdinalCandidates(vec![1, 3])
    );
    let plan = plan_max_attachment_sequence(&owner, scope(), Some(prior(&[])), &[], &[]).unwrap();
    assert_eq!(
        plan.stale_after_observed_upserts(Some(&[])).unwrap(),
        StaleOrdinalCandidates(vec![])
    );
}
#[test]
fn refuses_missing_duplicate_foreign_or_inconsistent_snapshot() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let input = [prepared(&owner, 2)];
    let observations = [observation(2, true, false)];
    assert!(plan_max_attachment_sequence(&owner, scope(), None, &input, &observations).is_err());
    assert!(plan_max_attachment_sequence(
        &owner,
        scope(),
        Some(CompletePriorOrdinals {
            complete: false,
            ..prior(&[2])
        }),
        &input,
        &observations
    )
    .is_err());
    assert!(plan_max_attachment_sequence(
        &owner,
        scope(),
        Some(prior(&[2, 2])),
        &input,
        &observations
    )
    .is_err());
    assert!(
        plan_max_attachment_sequence(&owner, scope(), Some(prior(&[])), &input, &observations)
            .is_err()
    );
    assert!(plan_max_attachment_sequence(
        &owner,
        scope(),
        Some(prior(&[2])),
        &[prepared(&owner, 2), prepared(&owner, 2)],
        &[observations[0], observations[0]]
    )
    .is_err());
    let wrong = AttachmentObservation {
        scope: AttachmentScope {
            owner: "foreign",
            ..attachment_scope(2)
        },
        ..observations[0]
    };
    assert!(
        plan_max_attachment_sequence(&owner, scope(), Some(prior(&[2])), &input, &[wrong]).is_err()
    );
}
#[test]
fn refuses_wrong_order_wrong_effect_foreign_or_unverified_receipts() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let input = [prepared(&owner, 2), prepared(&owner, 4)];
    let observations = [observation(2, true, false), observation(4, false, false)];
    let plan =
        plan_max_attachment_sequence(&owner, scope(), Some(prior(&[2, 9])), &input, &observations)
            .unwrap();
    let a = receipt(2, ObservedOrdinalEffect::Unchanged);
    let b = receipt(4, ObservedOrdinalEffect::Inserted);
    for changed in [
        OrdinalEffectObservation {
            exact_intended_state_verified: false,
            ..b
        },
        OrdinalEffectObservation {
            effect: ObservedOrdinalEffect::Unchanged,
            ..b
        },
        OrdinalEffectObservation {
            scope: MaxMessageScope {
                owner: "foreign",
                ..scope()
            },
            ..b
        },
    ] {
        assert!(plan
            .stale_after_observed_upserts(Some(&[a, changed]))
            .is_err());
    }
    assert!(plan.stale_after_observed_upserts(Some(&[b, a])).is_err());
    assert!(plan.stale_after_observed_upserts(Some(&[a])).is_err());
}
