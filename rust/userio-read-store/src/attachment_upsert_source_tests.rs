use super::*;

fn scope() -> AttachmentScope<'static> {
    AttachmentScope {
        owner: "fictional-owner",
        source: "local",
        message_id: "fictional-key",
        conversation_id: "fictional-chat",
        idx: 3,
    }
}
fn defaults() -> AttachmentDefaultLexemes<'static> {
    AttachmentDefaultLexemes {
        kind: None,
        content_type: Some(""),
        filename: None,
        size: Some(12),
    }
}
fn equality() -> OpaqueFieldEquality {
    OpaqueFieldEquality {
        src: true,
        attachment_id: true,
        provider_ref: true,
        transcript: true,
        transcription_status: true,
        transcription_model: true,
        provider_media_id: true,
    }
}
fn exact() -> AttachmentObservation<'static> {
    AttachmentObservation {
        scope: scope(),
        exact_parent_verified: true,
        existing: ObservedAttachment::Present {
            kind: "doc",
            content_type: "application/octet-stream",
            filename: "attachment-3",
            size: Some(12),
            opaque_equal: Some(equality()),
        },
    }
}
#[test]
fn legacy_defaults_and_retained_ordinal() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let p = prepare_attachment(&owner, scope(), defaults()).unwrap();
    assert_eq!(
        (p.kind, p.content_type, p.filename.as_str(), p.size),
        ("doc", "application/octet-stream", "attachment-3", Some(12))
    );
    let p = prepare_attachment(
        &owner,
        AttachmentScope { idx: -1, ..scope() },
        AttachmentDefaultLexemes {
            size: None,
            ..defaults()
        },
    )
    .unwrap();
    assert_eq!(p.filename, "attachment--1");
}
#[test]
fn absence_and_exact_equal_skip_or_historical_replace() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let p = prepare_attachment(&owner, scope(), defaults()).unwrap();
    let absent = AttachmentObservation {
        existing: ObservedAttachment::Absent,
        ..exact()
    };
    assert_eq!(
        p.propose(true, Some(absent)),
        Ok(AttachmentProposal::InsertCandidate {
            summary_invalidation_candidate: true
        })
    );
    assert_eq!(
        p.propose(true, Some(exact())),
        Ok(AttachmentProposal::Unchanged)
    );
    assert_eq!(
        p.propose(false, Some(exact())),
        Ok(AttachmentProposal::ReplacementRequiresCompleteSnapshot {
            summary_invalidation_candidate: false
        })
    );
}
#[test]
fn all_fields_must_match_and_replacement_remains_withheld() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let p = prepare_attachment(&owner, scope(), defaults()).unwrap();
    for opaque in [
        OpaqueFieldEquality {
            src: false,
            ..equality()
        },
        OpaqueFieldEquality {
            attachment_id: false,
            ..equality()
        },
        OpaqueFieldEquality {
            provider_ref: false,
            ..equality()
        },
        OpaqueFieldEquality {
            transcript: false,
            ..equality()
        },
        OpaqueFieldEquality {
            transcription_status: false,
            ..equality()
        },
        OpaqueFieldEquality {
            transcription_model: false,
            ..equality()
        },
        OpaqueFieldEquality {
            provider_media_id: false,
            ..equality()
        },
    ] {
        let o = AttachmentObservation {
            existing: ObservedAttachment::Present {
                kind: "doc",
                content_type: "application/octet-stream",
                filename: "attachment-3",
                size: Some(12),
                opaque_equal: Some(opaque),
            },
            ..exact()
        };
        assert_eq!(
            p.propose(true, Some(o)),
            Ok(AttachmentProposal::ReplacementRequiresCompleteSnapshot {
                summary_invalidation_candidate: true
            })
        );
    }
    for (kind, content_type, filename, size) in [
        (
            "other",
            "application/octet-stream",
            "attachment-3",
            Some(12),
        ),
        ("doc", "other", "attachment-3", Some(12)),
        ("doc", "application/octet-stream", "other", Some(12)),
        ("doc", "application/octet-stream", "attachment-3", None),
    ] {
        let o = AttachmentObservation {
            existing: ObservedAttachment::Present {
                kind,
                content_type,
                filename,
                size,
                opaque_equal: Some(equality()),
            },
            ..exact()
        };
        assert_eq!(
            p.propose(true, Some(o)),
            Ok(AttachmentProposal::ReplacementRequiresCompleteSnapshot {
                summary_invalidation_candidate: true
            })
        );
    }
}
#[test]
fn missing_foreign_or_unverified_parent_refuses() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let p = prepare_attachment(&owner, scope(), defaults()).unwrap();
    assert_eq!(
        p.propose(true, None),
        Err(AttachmentFactsError::MissingObservation)
    );
    let incomplete = AttachmentObservation {
        existing: ObservedAttachment::Present {
            kind: "doc",
            content_type: "application/octet-stream",
            filename: "attachment-3",
            size: Some(12),
            opaque_equal: None,
        },
        ..exact()
    };
    assert_eq!(
        p.propose(true, Some(incomplete)),
        Err(AttachmentFactsError::MissingObservation)
    );
    for wrong in [
        AttachmentScope {
            owner: "foreign",
            ..scope()
        },
        AttachmentScope {
            source: "other",
            ..scope()
        },
        AttachmentScope {
            message_id: "different",
            ..scope()
        },
        AttachmentScope {
            conversation_id: "different",
            ..scope()
        },
        AttachmentScope { idx: 4, ..scope() },
    ] {
        assert!(p
            .propose(
                true,
                Some(AttachmentObservation {
                    scope: wrong,
                    ..exact()
                })
            )
            .is_err());
    }
    assert!(p
        .propose(
            true,
            Some(AttachmentObservation {
                exact_parent_verified: false,
                ..exact()
            })
        )
        .is_err());
}
