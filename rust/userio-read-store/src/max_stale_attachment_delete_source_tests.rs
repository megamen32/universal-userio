use super::*;
use crate::{
    attachment_upsert_source::{
        max_ordinals::{
            plan_max_attachment_sequence, CompletePriorOrdinals, MaxMessageScope,
            ObservedOrdinalEffect,
        },
        prepare_attachment, AttachmentDefaultLexemes, AttachmentObservation, AttachmentScope,
        ObservedAttachment, OpaqueFieldEquality,
    },
    AdmittedOwner,
};
use rusqlite::{params_from_iter, types::Value, Connection};

fn scope() -> MaxMessageScope<'static> {
    MaxMessageScope {
        owner: "fictional-owner-a",
        source: "max",
        message_id: "fictional-message",
        conversation_id: "fictional-chat",
    }
}
fn prior(indices: &[i64]) -> CompletePriorOrdinals<'_> {
    CompletePriorOrdinals {
        scope: scope(),
        exact_parent_verified: true,
        complete: true,
        indices,
    }
}

#[test]
fn no_statement_before_observed_upserts_or_for_empty_stale() {
    let owner = AdmittedOwner::from_admission("fictional-owner-a").unwrap();
    let plan = plan_max_attachment_sequence(&owner, scope(), Some(prior(&[])), &[], &[]).unwrap();
    assert!(matches!(
        plan.stale_delete_source_candidate(None),
        Err(MaxOrdinalError::MissingUpsertObservations)
    ));
    assert!(plan
        .stale_delete_source_candidate(Some(&[]))
        .unwrap()
        .is_none());
}

#[test]
fn exact_bound_source_placeholder_count_and_fictional_rollback() {
    let owner = AdmittedOwner::from_admission("fictional-owner-a").unwrap();
    let attachment_scope = AttachmentScope {
        owner: scope().owner,
        source: scope().source,
        message_id: scope().message_id,
        conversation_id: scope().conversation_id,
        idx: 7,
    };
    let prepared = prepare_attachment(
        &owner,
        attachment_scope,
        AttachmentDefaultLexemes {
            kind: None,
            content_type: None,
            filename: None,
            size: None,
        },
    )
    .unwrap();
    let observation = AttachmentObservation {
        scope: attachment_scope,
        exact_parent_verified: true,
        existing: ObservedAttachment::Present {
            kind: "doc",
            content_type: "application/octet-stream",
            filename: "attachment-7",
            size: None,
            opaque_equal: Some(OpaqueFieldEquality {
                src: true,
                attachment_id: true,
                provider_ref: true,
                transcript: true,
                transcription_status: true,
                transcription_model: true,
                provider_media_id: true,
            }),
        },
    };
    let incoming = [prepared];
    let plan = plan_max_attachment_sequence(
        &owner,
        scope(),
        Some(prior(&[7, 3, 1])),
        &incoming,
        &[observation],
    )
    .unwrap();
    let receipt = OrdinalEffectObservation {
        scope: scope(),
        idx: 7,
        exact_intended_state_verified: true,
        effect: ObservedOrdinalEffect::Unchanged,
    };
    assert!(plan
        .stale_delete_source_candidate(Some(&[OrdinalEffectObservation {
            exact_intended_state_verified: false,
            ..receipt
        }]))
        .is_err());
    let source = plan
        .stale_delete_source_candidate(Some(&[receipt]))
        .unwrap()
        .unwrap();
    assert_eq!(source.sorted_ordinals, vec![1, 3]);
    assert_eq!(source.statement,"DELETE FROM message_attachments WHERE user_id=? AND source='max' AND message_id=? AND idx IN (?,?)");
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,PRIMARY KEY(user_id,source,message_id,idx));
        INSERT INTO message_attachments VALUES
        ('fictional-owner-a','max','fictional-message',1),('fictional-owner-a','max','fictional-message',3),('fictional-owner-a','max','fictional-message',7),
        ('fictional-owner-b','max','fictional-message',1),('fictional-owner-a','local','fictional-message',1),('fictional-owner-a','max','other-message',1)").unwrap();
    let tx = db.transaction().unwrap();
    let mut parameters = vec![
        Value::Text(source.owner.into()),
        Value::Text(source.message_id.into()),
    ];
    parameters.extend(
        source
            .sorted_ordinals
            .iter()
            .map(|idx| Value::Integer(*idx)),
    );
    // Fictional test only; no production executor exists.
    assert_eq!(
        tx.execute(&source.statement, params_from_iter(parameters))
            .unwrap(),
        2
    );
    assert_eq!(tx.query_row("SELECT COUNT(*) FROM message_attachments WHERE user_id='fictional-owner-a' AND source='max' AND message_id='fictional-message' AND idx=7",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    assert_eq!(
        tx.query_row("SELECT COUNT(*) FROM message_attachments", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        4
    );
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM message_attachments", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        6
    );
}
