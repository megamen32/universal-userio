use super::*;

fn owner() -> AdmittedOwner<'static> {
    AdmittedOwner::from_admission("fictional-owner").unwrap()
}
fn row() -> ContextMetadataRow {
    ContextMetadataRow {
        rowid: 7,
        source: " local ".into(),
        message_id: " toy ".into(),
        direction: " in  coming ".into(),
        received_at: 1700000000.125,
    }
}
fn obs<'a>(
    r: &'a ContextMetadataRow,
    a: &'a [AttachmentMetadata<'a>],
) -> ContextMetadataObservation<'a> {
    ContextMetadataObservation {
        owner: "fictional-owner",
        conversation_id: "fictional-chat",
        rowid: r.rowid,
        source: &r.source,
        message_id: &r.message_id,
        direction: &r.direction,
        received_at: r.received_at,
        timestamp_lexeme: Some("1700000000.125"),
        sender_lexeme: Some("  Ёж\u{1c} toy  "),
        attachments: Some(a),
    }
}
const WIRE: &str = r#"{"message_rowid":7,"anchor_id":"rowid:7","source":"local","message_id":"toy","sender":"Ёж toy","direction":"in coming","received_at":1700000000.125,"body":"","attachments":[{"kind":"document","filename":"x\nё","size":0,"attachment_id":""}],"body_truncated":false}"#;
#[test]
fn legacy_exact_order_unicode_null_omission_and_budget_link() {
    let r = row();
    let a = [AttachmentMetadata {
        idx: 0,
        kind: Some("document"),
        content_type: None,
        filename: Some("x\nё"),
        size: Some(0),
        attachment_id: Some(""),
    }];
    let o = obs(&r, &a);
    let wire = context_metadata_wire(&owner(), "fictional-chat", &r, &o).unwrap();
    assert_eq!(wire, WIRE);
    use crate::bounded_context_final_budget::{
        project_context_budget, ContextCandidateObservation,
    };
    let budget_obs = ContextCandidateObservation {
        owner: o.owner,
        conversation_id: o.conversation_id,
        rowid: o.rowid,
        source: o.source,
        message_id: o.message_id,
        direction: o.direction,
        received_at: o.received_at,
        sender_lexeme: o.sender_lexeme,
        body_lexeme: Some(""),
        attachment_list_nonempty: Some(true),
        metadata_wire: Some(&wire),
    };
    let result = project_context_budget(
        &owner(),
        "fictional-chat",
        &[ContextMetadataRow {
            rowid: r.rowid,
            source: r.source.clone(),
            message_id: r.message_id.clone(),
            direction: r.direction.clone(),
            received_at: r.received_at,
        }],
        &[budget_obs],
        1,
        1000,
    )
    .unwrap();
    assert_eq!(result[0].metadata_wire, WIRE);
}
#[test]
fn refuses_missing_foreign_or_noncanonical_timestamp_and_repeated_ordinals() {
    let r = row();
    let mut o = obs(&r, &[]);
    o.timestamp_lexeme = None;
    assert_eq!(
        context_metadata_wire(&owner(), "fictional-chat", &r, &o),
        Err(WireError::MissingObservation)
    );
    o.timestamp_lexeme = Some("1700000000.1250");
    assert_eq!(
        context_metadata_wire(&owner(), "fictional-chat", &r, &o),
        Err(WireError::UnsupportedLexeme)
    );
    o.owner = "other";
    assert_eq!(
        context_metadata_wire(&owner(), "fictional-chat", &r, &o),
        Err(WireError::IncoherentObservation)
    );
    let a: Vec<_> = (0..9)
        .map(|i| AttachmentMetadata {
            idx: i,
            kind: None,
            content_type: None,
            filename: None,
            size: None,
            attachment_id: None,
        })
        .collect();
    let wire = context_metadata_wire(&owner(), "fictional-chat", &r, &obs(&r, &a)).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&wire).unwrap()["attachments"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
}
